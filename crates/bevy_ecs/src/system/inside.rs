use core::{marker::PhantomData, ops::{Deref, DerefMut}};
use alloc::{boxed::Box, vec::Vec};
use bevy_platform::sync::{Arc, Mutex, Weak};

use crate::{change_detection::{DetectChangesMut, Tick}, lifecycle::Insert, observer::On, resource::Resource, system::{ReadOnlySystemParam, Res, ResMut, SystemAccess, SystemMeta, SystemParam, SystemParamItem, SystemParamValidationError, SystemState}, world::{AsInnerWorld, FromWorld, World, WorldId, unsafe_world_cell::UnsafeWorldCell}};

/// A [`SystemParam`] that gives shared access to a [singleton world].
///
/// Applies the system parameter `P` to the [`InnerWorld`] stored by the resource `R`.
/// If you need mutable access, use `InsideMut` instead.
///
/// This [`SystemParam`] fails validation if `R` doesn't exist, if `R` doesn't contain its world,
/// or if `P` fails validation in the inner world. This will cause a panic. To skip this system
/// without panicking when the world is missing, use [`If<Inside<R, P>>`](crate::system::If).
///
/// Use [`Option<Inside<R, P>>`] instead if the world might not always exist
/// and you want to handle that case yourself.
///
/// [singleton world]: crate::world::InnerWorld#singleton-worlds
/// [`InnerWorld`]: crate::world::InnerWorld
pub struct Inside<'w, 's, R, P>
where
    R: Resource + AsInnerWorld,
    P: ReadOnlySystemParam + 'static,
{
    item: SystemParamItem<'w, 's, P>,
    _world: PhantomData<R>,
}

#[doc(hidden)]
pub struct InsideState<R, P>
where
    R: Resource + AsInnerWorld,
    P: SystemParam + 'static,
{
    state: Option<SystemState<P>>,
    pending: Arc<Mutex<PendingSystemState<P>>>,
    contained: <Res<'static, R> as SystemParam>::State,
}

// SAFETY: The only `World` access (`Res<R>`) is read-only.
unsafe impl<R, P> ReadOnlySystemParam for Inside<'_, '_, R, P>
where
    R: Resource + AsInnerWorld,
    P: ReadOnlySystemParam,
{}

// SAFETY: The only `World` access is registered by `Res<R>::init_access`, and the inner world is
// only reached through `&R`, so every inner world access is covered by that read access.
unsafe impl<R, P> SystemParam for Inside<'_, '_, R, P>
where
    R: Resource + AsInnerWorld,
    P: ReadOnlySystemParam,
{
    type State = InsideState<R, P>;
    type Item<'w, 's> = Inside<'w, 's, R, P>;

    fn init_state(world: &mut World) -> Self::State {
        let mut pending = PendingSystemState::default();

        // initialize the pending state when the inner world already exists
        if let Some(mut container) = world.get_resource_mut::<R>()
            && let Some(mut inner) = container.bypass_change_detection().inner_world_mut().get_mut()
        {
            pending.initialize(&mut inner);
        }

        let pending = Arc::new(Mutex::new(pending));
        world.init_resource::<StateInitializers<R>>();
        world.resource_mut::<StateInitializers<R>>().add(&pending);

        InsideState {
            state: None,
            pending,
            contained: Res::<R>::init_state(world),
        }
    }

    fn init_access(
        state: &Self::State,
        system_meta: &mut SystemMeta,
        system_access: &mut SystemAccess,
        world: &mut World,
    ) {
        Res::<R>::init_access(&state.contained, system_meta, system_access, world);
    }

    #[inline]
    unsafe fn get_param<'w, 's>(
        state: &'s mut Self::State,
        system_meta: &SystemMeta,
        world: UnsafeWorldCell<'w>,
        change_tick: Tick,
    ) -> Result<Self::Item<'w, 's>, SystemParamValidationError> {
        // SAFETY:
        // - The caller ensures that `world` is the same one that `init_state` was called with.
        // - The caller ensures that no other `SystemParam`s will conflict with the accesses we have registered.
        let inner_world = unsafe {
            Res::<R>::get_param(
                &mut state.contained,
                system_meta,
                world,
                change_tick,
            )?
        };

        let Some(inner) = inner_world.into_inner().inner_world().get() else {
            return Err(SystemParamValidationError::invalid::<Self>(
                "The `InnerWorld` doesn't contain its world",
            ));
        };

        // take the state initialized fot the inner world
        if !state.state.as_ref().is_some_and(|state| state.matches_world(inner.id())) {
            state.state = state.pending.lock().unwrap().take();
        }

        let Some(inner_state) = state.state.as_mut().filter(|state| state.matches_world(inner.id())) else {
            return Err(SystemParamValidationError::invalid::<Self>(
                "The system state has not been initialized for the inner world",
            ));
        };
        let item = inner_state.get(inner)?;
        Ok(Inside { item, _world: PhantomData })
    }
}

impl<'w, 's, R, P> Inside<'w, 's, R, P>
where
    R: Resource + AsInnerWorld,
    P: ReadOnlySystemParam,
{
    /// Returns the inner item with ownership.
    pub fn into_inner(self) -> SystemParamItem<'w, 's, P> {
        self.item
    }
}

impl<'w, 's, R, P> Deref for Inside<'w, 's, R, P>
where
    R: Resource + AsInnerWorld,
    P: ReadOnlySystemParam,
{
    type Target = SystemParamItem<'w, 's, P>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.item
    }
}

impl<'w, 's, R, P> DerefMut for Inside<'w, 's, R, P>
where
    R: Resource + AsInnerWorld,
    P: ReadOnlySystemParam,
{
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.item
    }
}

impl<'a, 'w, 's, R, P> IntoIterator for &'a Inside<'w, 's, R, P>
where
    R: Resource + AsInnerWorld,
    P: ReadOnlySystemParam,
    &'a SystemParamItem<'w, 's, P>: IntoIterator,
{
    type Item = <&'a SystemParamItem<'w, 's, P> as IntoIterator>::Item;
    type IntoIter = <&'a SystemParamItem<'w, 's, P> as IntoIterator>::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        (&self.item).into_iter()
    }
}

/// A temporary storage for system state initialized by `init_state`, or by an observer when the
/// inner world is inserted.
/// 
/// The system `state` is taken when `get_param` is called, allowing systems to run immediately
/// after the inner world is inserted.
/// 
/// `current_world_id` stores the ID for the world the system parameter's state was initialized with.
/// This is checked by the observer to avoid recreating the system state for a world that is removed
/// and reinserted.
struct PendingSystemState<P: SystemParam + 'static> {
    state: Option<SystemState<P>>,
    current_world_id: Option<WorldId>,
}

impl<P: SystemParam + 'static> Default for PendingSystemState<P> {
    fn default() -> Self {
        Self {
            state: None,
            current_world_id: None,
        }
    }
}

impl<P: SystemParam + 'static> PendingSystemState<P> {
    fn initialize(&mut self, world: &mut World) {
        // skip when the current system state was already initialized for this world
        if self.current_world_id != Some(world.id()) {
            self.state = Some(SystemState::new(world));
            self.current_world_id = Some(world.id());
        }
    }

    fn take(&mut self) -> Option<SystemState<P>> {
        self.state.take()
    }
}

/// A trait for initializing system state for an inner world.
/// 
/// This allows every [`PendingSystemState`] with generic `P` to be tracked by [`StateInitializers`].
trait InitializeState: Send + Sync {
    /// Initializes a [`SystemState`] for `world`, or returns `false` if the system parameter was
    /// removed.
    fn initialize(&self, world: &mut World) -> bool;
}

impl<P: SystemParam + 'static> InitializeState for Weak<Mutex<PendingSystemState<P>>> {
    fn initialize(&self, world: &mut World) -> bool {
        let Some(pending) = self.upgrade() else {
            return false;
        };
        pending.lock().unwrap().initialize(world);
        true
    }
}

/// Stores an [`InitializeState`] for every [`Inside`] system parameter accessing `R`.
/// 
/// Initializing the resource will add an observer that runs every initializer when `R` is inserted.
#[derive(Resource)]
struct StateInitializers<R: AsInnerWorld> {
    initializers: Vec<Box<dyn InitializeState>>,
    _world: PhantomData<R>,
}

impl<R: AsInnerWorld + Resource> FromWorld for StateInitializers<R> {
    fn from_world(world: &mut World) -> Self {
        world.add_observer(initialize_states::<R>);
        Self {
            initializers: Vec::new(),
            _world: PhantomData,
        }
    }
}

impl<R: AsInnerWorld> StateInitializers<R> {
    /// Adds initializer for `pending` to the list of initializers that run when `R` is inserted.
    ///
    /// Stores a [`Weak`] reference so the initializer stops running when the last [`Arc`]
    /// storing `pending` is dropped.
    fn add<P: SystemParam + 'static>(&mut self, pending: &Arc<Mutex<PendingSystemState<P>>>) {
        self.initializers.push(Box::new(Arc::downgrade(pending)));
    }
}

/// An observer that initializes the [`SystemState`] for every [`Inside`] system parameter
/// accessing the inner world stored by `R` when `R` is inserted.
fn initialize_states<R: AsInnerWorld + Resource>(
    _insert: On<Insert<R>>,
    mut inner_world: ResMut<R>,
    mut initializers: ResMut<StateInitializers<R>>,
) {
    // skip an `R` inserted without a world
    let Some(mut world) = inner_world.inner_world_mut().get_mut() else {
        return;
    };

    // drop the initializers for removed system parameters
    initializers.initializers.retain(|initializer| {
        initializer.initialize(&mut world)
    });
}