use alloc::{boxed::Box, vec, vec::Vec};
use bevy_platform::{
    collections::{HashMap, HashSet},
    prelude::format,
    sync::{Arc, Mutex, Weak},
};
use bevy_utils::DebugName;
use core::{
    marker::PhantomData,
    ops::{Deref, DerefMut},
    slice,
};

use crate::{
    change_detection::{DetectChangesMut, Tick},
    entity_disabling::Disabled,
    error::{BevyError, ErrorContext},
    lifecycle::Insert,
    observer::On,
    query::{Allow, Has},
    resource::Resource,
    system::{
        Query, ReadOnlySystemParam, Res, ResMut, SystemAccess, SystemMeta, SystemParam,
        SystemParamItem, SystemParamValidationError, SystemState,
    },
    world::{
        unsafe_world_cell::UnsafeWorldCell, DeferredWorld, FromWorld, NestedWorld, World, WorldId,
    },
};

/// A [`SystemParam`] that gives shared access to a [singleton world].
///
/// Applies the inner system parameter `P` to the world stored by the [`NestedWorld`] resource `W`.
/// If you need mutable access, use [`InsideMut`] instead.
///
/// This [`SystemParam`] fails validation if the world doesn't exist or if the inner system parameter
/// fails validation in the nested world. This will cause a panic.
///
/// # Similar parameters
///
/// - [`InsideMut`] - Mutable access to the nested world.
/// - [`InsideEach`] - Shared access to [many worlds] of a single type.
/// - [`Option<Inside>`] - Shared access to the nested world, where failed validation returns `None`.
/// - [`If<Inside>`] - Shared access to the nested world, where failed validation skips the system.
///
/// # Deferred
///
/// Deferred mutations queued by the inner system parameter, such as [`Commands`](crate::system::Commands),
/// are not applied. Use [`InsideMut`] if you need to apply commands to the nested world.
///
/// [singleton world]: crate::world::NestedWorld#singleton-worlds
/// [many worlds]: crate::world::NestedWorld#many-worlds
/// [`NestedWorld`]: crate::world::NestedWorld
/// [`If<Inside>`]: crate::system::If
pub struct Inside<'w, 's, W, P>
where
    W: Resource + NestedWorld,
    P: ReadOnlySystemParam + 'static,
{
    item: SystemParamItem<'w, 's, P>,
    _world: PhantomData<W>,
}

#[doc(hidden)]
pub struct InsideState<W, P>
where
    W: Resource + NestedWorld,
    P: SystemParam + 'static,
{
    state: Option<SystemState<P>>,
    pending: Arc<Mutex<PendingSystemStates<P>>>,
    nested_world: <Res<'static, W> as SystemParam>::State,
}

// SAFETY: The only `World` access (`Res<W>`) is read-only.
unsafe impl<W, P> ReadOnlySystemParam for Inside<'_, '_, W, P>
where
    W: Resource + NestedWorld,
    P: ReadOnlySystemParam,
{
}

// SAFETY: The only `World` access is registered by `Res<W>::init_access`, and the nested world is
// only reached through `&W`, so every nested world access is covered by that read access.
unsafe impl<W, P> SystemParam for Inside<'_, '_, W, P>
where
    W: Resource + NestedWorld,
    P: ReadOnlySystemParam,
{
    type State = InsideState<W, P>;
    type Item<'w, 's> = Inside<'w, 's, W, P>;

    fn init_state(world: &mut World) -> Self::State {
        let mut pending = PendingSystemStates::default();

        // initialize the pending state when the nested world already exists
        if let Some(mut container) = world.get_resource_mut::<W>() {
            let nested_world = container.bypass_change_detection().world_mut();
            pending.initialize(nested_world);
        }

        let pending = Arc::new(Mutex::new(pending));
        world.init_resource::<StateInitializers<W>>();
        world.resource_mut::<StateInitializers<W>>().add(&pending);

        InsideState {
            state: None,
            pending,
            nested_world: Res::<W>::init_state(world),
        }
    }

    fn init_access(
        state: &Self::State,
        system_meta: &mut SystemMeta,
        system_access: &mut SystemAccess,
        world: &mut World,
    ) {
        Res::<W>::init_access(&state.nested_world, system_meta, system_access, world);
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
        let nested_world = unsafe {
            Res::<W>::get_param(&mut state.nested_world, system_meta, world, change_tick)?
        };
        let nested_world = nested_world.into_inner().world();
        let world_id = nested_world.id();

        // take the state initialized for the nested world and drop the states of replaced worlds
        if !state
            .state
            .as_ref()
            .is_some_and(|state| state.matches_world(world_id))
        {
            let mut pending = state.pending.lock().unwrap();
            state.state = pending.states.remove(&world_id);
            pending.states.clear();
            pending.initialized.retain(|id| *id == world_id);
        }

        let Some(system_state) = state
            .state
            .as_mut()
            .filter(|state| state.matches_world(world_id))
        else {
            return Err(SystemParamValidationError::invalid::<Self>(
                "The system state has not been initialized for the nested world",
            ));
        };

        let item = system_state.get(nested_world)?;
        Ok(Inside {
            item,
            _world: PhantomData,
        })
    }
}

impl<'w, 's, W, P> Inside<'w, 's, W, P>
where
    W: Resource + NestedWorld,
    P: ReadOnlySystemParam,
{
    /// Returns the inner item with ownership.
    pub fn into_inner(self) -> SystemParamItem<'w, 's, P> {
        self.item
    }
}

impl<'w, 's, W, P> Deref for Inside<'w, 's, W, P>
where
    W: Resource + NestedWorld,
    P: ReadOnlySystemParam,
{
    type Target = SystemParamItem<'w, 's, P>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.item
    }
}

impl<'w, 's, W, P> DerefMut for Inside<'w, 's, W, P>
where
    W: Resource + NestedWorld,
    P: ReadOnlySystemParam,
{
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.item
    }
}

impl<'a, 'w, 's, W, P> IntoIterator for &'a Inside<'w, 's, W, P>
where
    W: Resource + NestedWorld,
    P: ReadOnlySystemParam,
    &'a SystemParamItem<'w, 's, P>: IntoIterator,
{
    type Item = <&'a SystemParamItem<'w, 's, P> as IntoIterator>::Item;
    type IntoIter = <&'a SystemParamItem<'w, 's, P> as IntoIterator>::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        (&self.item).into_iter()
    }
}

/// A [`SystemParam`] that gives mutable access to a [singleton world].
///
/// Applies the inner system parameter `P` to the world stored by the [`NestedWorld`] resource `W`.
/// If you need shared access, use [`Inside`] instead.
///
/// This [`SystemParam`] fails validation if the world doesn't exist or if the inner system parameter
/// fails validation in the nested world. This will cause a panic.
///
/// # Similar parameters
///
/// - [`Inside`] - Shared access to the nested world.
/// - [`InsideEachMut`] - Mutable access to [many worlds] of a single type.
/// - [`Option<InsideMut>`] - Mutable access to the nested world, where failed validation returns `None`.
/// - [`If<InsideMut>`] - Mutable access to the nested world, where failed validation skips the system.
///
/// # Deferred
///
/// Deferred mutations queued by the inner system parameter, such as [`Commands`](crate::system::Commands),
/// are applied to the nested world at the next sync point. If `W` was removed or replaced before then,
/// the mutations are discarded and an error is passed to the [fallback error handler].
///
/// If the nested world doesn't exist when the system is initialized, the system is assumed to queue
/// deferred mutations, which can add sync points after it and reduce parallelism. Insert `W` before
/// the system first runs for the best performance.
///
/// [singleton world]: crate::world::NestedWorld#singleton-worlds
/// [many worlds]: crate::world::NestedWorld#many-worlds
/// [`NestedWorld`]: crate::world::NestedWorld
/// [`If<InsideMut>`]: crate::system::If
/// [fallback error handler]: crate::error::FallbackErrorHandler
pub struct InsideMut<'w, 's, W, P>
where
    W: Resource + NestedWorld,
    P: SystemParam + 'static,
{
    item: SystemParamItem<'w, 's, P>,
    _world: PhantomData<W>,
}

#[doc(hidden)]
pub struct InsideMutState<W, P>
where
    W: Resource + NestedWorld,
    P: SystemParam + 'static,
{
    state: Option<SystemState<P>>,
    apply_deferred: bool,
    nested_world: <ResMut<'static, W> as SystemParam>::State,
}

// SAFETY: The only `World` access is registered by `ResMut<W>::init_access`, and the nested world is
// only reached through `&mut W`, so every nested world access is covered by that write access.
unsafe impl<W, P> SystemParam for InsideMut<'_, '_, W, P>
where
    W: Resource + NestedWorld,
    P: SystemParam,
{
    type State = InsideMutState<W, P>;
    type Item<'w, 's> = InsideMut<'w, 's, W, P>;

    fn init_state(world: &mut World) -> Self::State {
        // initialize the state when the nested world already exists
        let state = world
            .get_resource_mut::<W>()
            .map(|mut container| SystemState::new(container.bypass_change_detection().world_mut()));
        InsideMutState {
            state,
            apply_deferred: false,
            nested_world: ResMut::<W>::init_state(world),
        }
    }

    fn init_access(
        state: &Self::State,
        system_meta: &mut SystemMeta,
        system_access: &mut SystemAccess,
        world: &mut World,
    ) {
        ResMut::<W>::init_access(&state.nested_world, system_meta, system_access, world);

        // assume deferred mutations if the system state is unknown
        if state
            .state
            .as_ref()
            .is_none_or(|system_state| system_state.meta().has_deferred())
        {
            system_meta.set_has_deferred();
        }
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
        let nested_world = unsafe {
            ResMut::<W>::get_param(&mut state.nested_world, system_meta, world, change_tick)?
        };
        let nested_world = nested_world.into_inner().world_mut();
        let world_id = nested_world.id();

        // discard the state if the nested world was replaced
        if state
            .state
            .as_ref()
            .is_some_and(|system_state| !system_state.matches_world(world_id))
        {
            state.state = None;
        }
        let system_state = state
            .state
            .get_or_insert_with(|| SystemState::new(nested_world));
        let has_deferred = system_state.meta().has_deferred();

        let item = system_state.get_mut(nested_world)?;

        if has_deferred {
            state.apply_deferred = true;
        }

        Ok(InsideMut {
            item,
            _world: PhantomData,
        })
    }

    fn apply(state: &mut Self::State, system_meta: &SystemMeta, world: &mut World) {
        Self::queue(state, system_meta, world.into());
    }

    fn queue(state: &mut Self::State, system_meta: &SystemMeta, mut world: DeferredWorld) {
        if !state.apply_deferred {
            return;
        }
        state.apply_deferred = false;

        // apply the deferred mutations if `W` still stores the world they were queued for
        let error_handler = world.fallback_error_handler();
        if let Some(mut container) = world.get_resource_mut::<W>()
            && let Some(system_state) = state.state.as_mut()
            && system_state.matches_world(container.world().id())
        {
            system_state.apply(container.world_mut());
            return;
        }

        // discard the deferred mutations queued for a world that was removed or replaced
        state.state = None;

        let error = BevyError::from(format!(
            "`{}` was removed or replaced before the deferred mutations queued by `InsideMut` could be applied.",
            DebugName::type_name::<W>(),
        ));
        error_handler(
            error,
            ErrorContext::System {
                name: system_meta.name.clone(),
                last_run: system_meta.last_run,
            },
        );
    }
}

impl<'w, 's, W, P> InsideMut<'w, 's, W, P>
where
    W: Resource + NestedWorld,
    P: SystemParam,
{
    /// Returns the inner item with ownership.
    pub fn into_inner(self) -> SystemParamItem<'w, 's, P> {
        self.item
    }
}

impl<'w, 's, W, P> Deref for InsideMut<'w, 's, W, P>
where
    W: Resource + NestedWorld,
    P: SystemParam,
{
    type Target = SystemParamItem<'w, 's, P>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.item
    }
}

impl<'w, 's, W, P> DerefMut for InsideMut<'w, 's, W, P>
where
    W: Resource + NestedWorld,
    P: SystemParam,
{
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.item
    }
}

impl<'a, 'w, 's, W, P> IntoIterator for &'a InsideMut<'w, 's, W, P>
where
    W: Resource + NestedWorld,
    P: SystemParam,
    &'a SystemParamItem<'w, 's, P>: IntoIterator,
{
    type Item = <&'a SystemParamItem<'w, 's, P> as IntoIterator>::Item;
    type IntoIter = <&'a SystemParamItem<'w, 's, P> as IntoIterator>::IntoIter;

    fn into_iter(self) -> Self::IntoIter {
        (&self.item).into_iter()
    }
}

type NestedWorldsQuery<'w, 's, D> = Query<'w, 's, (D, Has<Disabled>), Allow<Disabled>>;

/// A [`SystemParam`] that gives shared access to [many worlds] of a single type.
///
/// Applies the inner system parameter `P` to each world stored by the [`NestedWorld`] component `W`.
/// If you need mutable access, use [`InsideEachMut`] instead.
///
/// This [`SystemParam`] fails validation if the inner system parameter fails validation in any nested world.
/// This will cause a panic.
///
/// # Similar parameters
///
/// - [`InsideEachMut`] - Mutable access to each nested world.
/// - [`Inside`] - Shared access to a [singleton world].
/// - [`InsideEach<W, Option<P>>`] - Shared access to each nested world, where failed validation returns `None` for that world.
/// - [`If<InsideEach>`] - Shared access to each nested world, where failed validation skips the system.
///
/// # Per-world state
///
/// Each nested world has a separate state stored for the inner system parameter.
/// The state of a nested world is dropped the next time the system runs without it.
///
/// Worlds stored on entities with the [`Disabled`] component won't have the inner system parameter applied,
/// but the state will be kept until they are enabled again.
///
/// # Deferred
///
/// Deferred mutations queued by the inner system parameter, such as [`Commands`](crate::system::Commands),
/// are not applied. Use [`InsideEachMut`] if you need to apply commands to the nested worlds.
///
/// [many worlds]: crate::world::NestedWorld#many-worlds
/// [singleton world]: crate::world::NestedWorld#singleton-worlds
/// [`NestedWorld`]: crate::world::NestedWorld
/// [`Disabled`]: crate::entity_disabling::Disabled
/// [`If<InsideEach>`]: crate::system::If
pub struct InsideEach<'w, 's, W, P>
where
    W: NestedWorld,
    P: ReadOnlySystemParam + 'static,
{
    items: Vec<SystemParamItem<'w, 's, P>>,
    _world: PhantomData<W>,
}

#[doc(hidden)]
pub struct InsideEachState<W, P>
where
    W: NestedWorld,
    P: SystemParam + 'static,
{
    states: HashMap<WorldId, SystemState<P>>,
    pending: Arc<Mutex<PendingSystemStates<P>>>,
    nested_worlds: <NestedWorldsQuery<'static, 'static, &'static W> as SystemParam>::State,
}

// SAFETY: The only `World` access (`NestedWorldsQuery<&W>`) is read-only.
unsafe impl<W, P> ReadOnlySystemParam for InsideEach<'_, '_, W, P>
where
    W: NestedWorld,
    P: ReadOnlySystemParam,
{
}

// SAFETY: The only `World` access is registered by `NestedWorldsQuery::<&W>::init_access`, and the nested worlds
// are only reached through `&W`, so every nested world access is covered by that read access.
unsafe impl<W, P> SystemParam for InsideEach<'_, '_, W, P>
where
    W: NestedWorld,
    P: ReadOnlySystemParam,
{
    type State = InsideEachState<W, P>;
    type Item<'w, 's> = InsideEach<'w, 's, W, P>;

    fn init_state(world: &mut World) -> Self::State {
        let mut pending = PendingSystemStates::default();

        // initialize the pending states for nested worlds that already exist
        let mut nested_worlds = world.query_filtered::<&mut W, Allow<Disabled>>();
        for mut nested_world in nested_worlds.iter_mut(world) {
            pending.initialize(nested_world.bypass_change_detection().world_mut());
        }

        let pending = Arc::new(Mutex::new(pending));
        world.init_resource::<StateInitializers<W>>();
        world.resource_mut::<StateInitializers<W>>().add(&pending);

        InsideEachState {
            states: HashMap::default(),
            pending,
            nested_worlds: NestedWorldsQuery::<&W>::init_state(world),
        }
    }

    fn init_access(
        state: &Self::State,
        system_meta: &mut SystemMeta,
        system_access: &mut SystemAccess,
        world: &mut World,
    ) {
        NestedWorldsQuery::<&W>::init_access(
            &state.nested_worlds,
            system_meta,
            system_access,
            world,
        );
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
        let nested_worlds = unsafe {
            NestedWorldsQuery::<&W>::get_param(
                &mut state.nested_worlds,
                system_meta,
                world,
                change_tick,
            )?
        };
        let worlds: HashMap<WorldId, (&'w World, bool)> = nested_worlds
            .into_iter()
            .map(|(nested_world, disabled)| {
                let world = nested_world.world();
                (world.id(), (world, disabled))
            })
            .collect();

        // take the states initialized for new worlds and drop the states of removed worlds
        if worlds.len() != state.states.len()
            || worlds
                .keys()
                .any(|world_id| !state.states.contains_key(world_id))
        {
            let mut pending = state.pending.lock().unwrap();
            for world_id in worlds.keys() {
                if state.states.contains_key(world_id) {
                    continue;
                }
                let Some(system_state) = pending.states.remove(world_id) else {
                    return Err(SystemParamValidationError::invalid::<Self>(
                        "The system state has not been initialized for a nested world",
                    ));
                };
                state.states.insert(*world_id, system_state);
            }
            state
                .states
                .retain(|world_id, _| worlds.contains_key(world_id));
            pending
                .states
                .retain(|world_id, _| worlds.contains_key(world_id));
            pending
                .initialized
                .retain(|world_id| worlds.contains_key(world_id));
        }

        let mut items = Vec::with_capacity(worlds.len());
        for (world_id, system_state) in &mut state.states {
            let (world, disabled) = worlds[world_id];
            if disabled {
                continue;
            }
            items.push(system_state.get(world)?);
        }

        Ok(InsideEach {
            items,
            _world: PhantomData,
        })
    }
}

impl<'w, 's, W, P> InsideEach<'w, 's, W, P>
where
    W: NestedWorld,
    P: ReadOnlySystemParam,
{
    /// Returns an [`Iterator`] over the inner items, one for each nested world.
    ///
    /// This iterator is always guaranteed to return results from each enabled nested world once and only once.
    /// Iteration order is not guaranteed.
    ///
    /// # See also
    ///
    /// [`iter_mut`](Self::iter_mut) for mutable references to the inner items.
    pub fn iter(&self) -> slice::Iter<'_, SystemParamItem<'w, 's, P>> {
        self.items.iter()
    }

    /// Returns an [`Iterator`] over mutable references to the inner items, one for each nested world.
    ///
    /// This iterator is always guaranteed to return results from each enabled nested world once and only once.
    /// Iteration order is not guaranteed.
    ///
    /// # See also
    ///
    /// [`iter`](Self::iter) for shared references to the inner items.
    pub fn iter_mut(&mut self) -> slice::IterMut<'_, SystemParamItem<'w, 's, P>> {
        self.items.iter_mut()
    }
}

impl<'w, 's, W, P> IntoIterator for InsideEach<'w, 's, W, P>
where
    W: NestedWorld,
    P: ReadOnlySystemParam,
{
    type Item = SystemParamItem<'w, 's, P>;
    type IntoIter = vec::IntoIter<SystemParamItem<'w, 's, P>>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

impl<'a, 'w, 's, W, P> IntoIterator for &'a InsideEach<'w, 's, W, P>
where
    W: NestedWorld,
    P: ReadOnlySystemParam,
{
    type Item = &'a SystemParamItem<'w, 's, P>;
    type IntoIter = slice::Iter<'a, SystemParamItem<'w, 's, P>>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

impl<'a, 'w, 's, W, P> IntoIterator for &'a mut InsideEach<'w, 's, W, P>
where
    W: NestedWorld,
    P: ReadOnlySystemParam,
{
    type Item = &'a mut SystemParamItem<'w, 's, P>;
    type IntoIter = slice::IterMut<'a, SystemParamItem<'w, 's, P>>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.iter_mut()
    }
}

/// A [`SystemParam`] that gives mutable access to [many worlds] of a single type.
///
/// Applies the inner system parameter `P` to each world stored by the [`NestedWorld`] component `W`.
/// If you need shared access, use [`InsideEach`] instead.
///
/// This [`SystemParam`] fails validation if the inner system parameter fails validation in any nested world.
/// This will cause a panic.
///
/// # Similar parameters
///
/// - [`InsideEach`] - Shared access to each nested world.
/// - [`InsideMut`] - Mutable access to a [singleton world].
/// - [`InsideEachMut<W, Option<P>>`] - Mutable access to each nested world, where failed validation returns `None` for that world.
/// - [`If<InsideEachMut>`] - Mutable access to each nested world, where failed validation skips the system.
///
/// # Per-world state
///
/// Each nested world has a separate state stored for the inner system parameter.
/// The state of a nested world is dropped the next time the system runs without it.
///
/// Worlds stored on entities with the [`Disabled`] component won't have the inner system parameter applied,
/// but the state will be kept until they are enabled again.
///
/// # Deferred
///
/// Deferred mutations queued by the inner system parameter, such as [`Commands`](crate::system::Commands),
/// are applied to each nested world at the next sync point. If a nested world was removed or replaced before then,
/// its mutations are discarded and an error is passed to the [fallback error handler].
///
/// If no nested world exists when the system is initialized, the system is assumed to queue
/// deferred mutations, which can add sync points after it and reduce parallelism. Insert a `W` before
/// the system first runs for the best performance.
///
/// [many worlds]: crate::world::NestedWorld#many-worlds
/// [singleton world]: crate::world::NestedWorld#singleton-worlds
/// [`NestedWorld`]: crate::world::NestedWorld
/// [`Disabled`]: crate::entity_disabling::Disabled
/// [`If<InsideEachMut>`]: crate::system::If
/// [fallback error handler]: crate::error::FallbackErrorHandler
pub struct InsideEachMut<'w, 's, W, P>
where
    W: NestedWorld,
    P: SystemParam + 'static,
{
    items: Vec<SystemParamItem<'w, 's, P>>,
    _world: PhantomData<W>,
}

#[doc(hidden)]
pub struct InsideEachMutState<W, P>
where
    W: NestedWorld,
    P: SystemParam + 'static,
{
    states: HashMap<WorldId, SystemState<P>>,
    apply_deferred: HashSet<WorldId>,
    nested_worlds: <NestedWorldsQuery<'static, 'static, &'static mut W> as SystemParam>::State,
}

// SAFETY: The only `World` access is registered by `NestedWorldsQuery::<&mut W>::init_access`, and the nested worlds
// are only reached through `&mut W`, so every nested world access is covered by that write access.
unsafe impl<W, P> SystemParam for InsideEachMut<'_, '_, W, P>
where
    W: NestedWorld,
    P: SystemParam,
{
    type State = InsideEachMutState<W, P>;
    type Item<'w, 's> = InsideEachMut<'w, 's, W, P>;

    fn init_state(world: &mut World) -> Self::State {
        // initialize the states of nested worlds that already exist
        let mut states = HashMap::default();
        let mut nested_worlds = world.query_filtered::<&mut W, Allow<Disabled>>();
        for mut nested_world in nested_worlds.iter_mut(world) {
            let nested_world = nested_world.bypass_change_detection().world_mut();
            states.insert(nested_world.id(), SystemState::new(nested_world));
        }

        InsideEachMutState {
            states,
            apply_deferred: HashSet::default(),
            nested_worlds: NestedWorldsQuery::<&mut W>::init_state(world),
        }
    }

    fn init_access(
        state: &Self::State,
        system_meta: &mut SystemMeta,
        system_access: &mut SystemAccess,
        world: &mut World,
    ) {
        NestedWorldsQuery::<&mut W>::init_access(
            &state.nested_worlds,
            system_meta,
            system_access,
            world,
        );

        // assume deferred mutations if the system state is unknown
        if state
            .states
            .values()
            .next()
            .is_none_or(|system_state| system_state.meta().has_deferred())
        {
            system_meta.set_has_deferred();
        }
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
        let nested_worlds = unsafe {
            NestedWorldsQuery::<&mut W>::get_param(
                &mut state.nested_worlds,
                system_meta,
                world,
                change_tick,
            )?
        };
        let mut worlds: HashMap<WorldId, Option<&'w mut World>> = nested_worlds
            .into_iter()
            .map(|(nested_world, disabled)| {
                // skip disabled worlds without marking them as changed
                if disabled {
                    return (nested_world.world().id(), None);
                }
                let world = nested_world.into_inner().world_mut();
                (world.id(), Some(world))
            })
            .collect();

        // initialize the states of new worlds and drop the states of removed worlds
        for (world_id, world) in &mut worlds {
            if let Some(world) = world {
                state
                    .states
                    .entry(*world_id)
                    .or_insert_with(|| SystemState::new(world));
            }
        }
        state
            .states
            .retain(|world_id, _| worlds.contains_key(world_id));

        let mut items = Vec::with_capacity(worlds.len());
        for (world_id, system_state) in &mut state.states {
            let Some(world) = worlds.remove(world_id).unwrap() else {
                continue;
            };
            let has_deferred = system_state.meta().has_deferred();
            items.push(system_state.get_mut(world)?);
            if has_deferred {
                state.apply_deferred.insert(*world_id);
            }
        }

        Ok(InsideEachMut {
            items,
            _world: PhantomData,
        })
    }

    fn apply(state: &mut Self::State, system_meta: &SystemMeta, world: &mut World) {
        Self::queue(state, system_meta, world.into());
    }

    fn queue(state: &mut Self::State, system_meta: &SystemMeta, mut world: DeferredWorld) {
        if state.apply_deferred.is_empty() {
            return;
        }

        // apply the deferred mutations of every world that still exists
        let error_handler = world.fallback_error_handler();
        let mut nested_worlds = state.nested_worlds.query_mut(world.reborrow());
        for (mut nested_world, _) in nested_worlds.iter_mut() {
            let world_id = nested_world.world().id();
            if state.apply_deferred.remove(&world_id)
                && let Some(system_state) = state.states.get_mut(&world_id)
            {
                system_state.apply(nested_world.world_mut());
            }
        }

        // discard the deferred mutations queued for worlds that were removed or replaced
        for world_id in state.apply_deferred.drain() {
            state.states.remove(&world_id);

            let error = BevyError::from(format!(
                "`{}` was removed or replaced before the deferred mutations queued by `InsideEachMut` could be applied.",
                DebugName::type_name::<W>(),
            ));
            error_handler(
                error,
                ErrorContext::System {
                    name: system_meta.name.clone(),
                    last_run: system_meta.last_run,
                },
            );
        }
    }
}

impl<'w, 's, W, P> InsideEachMut<'w, 's, W, P>
where
    W: NestedWorld,
    P: SystemParam,
{
    /// Returns an [`Iterator`] over the inner items, one for each nested world.
    ///
    /// This iterator is always guaranteed to return results from each enabled nested world once and only once.
    /// Iteration order is not guaranteed.
    ///
    /// # See also
    ///
    /// [`iter_mut`](Self::iter_mut) for mutable references to the inner items.
    pub fn iter(&self) -> slice::Iter<'_, SystemParamItem<'w, 's, P>> {
        self.items.iter()
    }

    /// Returns an [`Iterator`] over mutable references to the inner items, one for each nested world.
    ///
    /// This iterator is always guaranteed to return results from each enabled nested world once and only once.
    /// Iteration order is not guaranteed.
    ///
    /// # See also
    ///
    /// [`iter`](Self::iter) for shared references to the inner items.
    pub fn iter_mut(&mut self) -> slice::IterMut<'_, SystemParamItem<'w, 's, P>> {
        self.items.iter_mut()
    }
}

impl<'w, 's, W, P> IntoIterator for InsideEachMut<'w, 's, W, P>
where
    W: NestedWorld,
    P: SystemParam,
{
    type Item = SystemParamItem<'w, 's, P>;
    type IntoIter = vec::IntoIter<SystemParamItem<'w, 's, P>>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

impl<'a, 'w, 's, W, P> IntoIterator for &'a InsideEachMut<'w, 's, W, P>
where
    W: NestedWorld,
    P: SystemParam,
{
    type Item = &'a SystemParamItem<'w, 's, P>;
    type IntoIter = slice::Iter<'a, SystemParamItem<'w, 's, P>>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

impl<'a, 'w, 's, W, P> IntoIterator for &'a mut InsideEachMut<'w, 's, W, P>
where
    W: NestedWorld,
    P: SystemParam,
{
    type Item = &'a mut SystemParamItem<'w, 's, P>;
    type IntoIter = slice::IterMut<'a, SystemParamItem<'w, 's, P>>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.iter_mut()
    }
}

/// A temporary storage for system states initialized by `init_state`, or by an observer when a
/// nested world is inserted.
///
/// A system state is taken from `states` when `get_param` is called, allowing systems to run
/// immediately after a nested world is inserted.
///
/// `initialized` stores the ID of every world a system state was initialized with, including states
/// that were taken. This is checked by the observer to avoid recreating the system state for a world
/// that is removed and reinserted.
struct PendingSystemStates<P: SystemParam + 'static> {
    states: HashMap<WorldId, SystemState<P>>,
    initialized: HashSet<WorldId>,
}

impl<P: SystemParam + 'static> Default for PendingSystemStates<P> {
    fn default() -> Self {
        Self {
            states: HashMap::default(),
            initialized: HashSet::default(),
        }
    }
}

impl<P: SystemParam + 'static> PendingSystemStates<P> {
    fn initialize(&mut self, world: &mut World) {
        // skip worlds that already have a system state
        if self.initialized.insert(world.id()) {
            self.states.insert(world.id(), SystemState::new(world));
        }
    }
}

/// A trait for initializing system state for a nested world.
///
/// This allows every [`PendingSystemStates`] with generic `P` to be tracked by [`StateInitializers`].
trait InitializeState: Send + Sync {
    /// Initializes a [`SystemState`] for `world`, or returns `false` if the system parameter was
    /// removed.
    fn initialize(&self, world: &mut World) -> bool;
}

impl<P: SystemParam + 'static> InitializeState for Weak<Mutex<PendingSystemStates<P>>> {
    fn initialize(&self, world: &mut World) -> bool {
        let Some(pending) = self.upgrade() else {
            return false;
        };
        pending.lock().unwrap().initialize(world);
        true
    }
}

/// Stores an [`InitializeState`] for every [`Inside`] and [`InsideEach`] system parameter accessing `W`.
///
/// Initializing the resource will add an observer that runs every initializer when `W` is inserted.
#[derive(Resource)]
struct StateInitializers<W: NestedWorld> {
    initializers: Vec<Box<dyn InitializeState>>,
    _world: PhantomData<W>,
}

impl<W: NestedWorld> FromWorld for StateInitializers<W> {
    fn from_world(world: &mut World) -> Self {
        world.add_observer(initialize_states::<W>);
        Self {
            initializers: Vec::new(),
            _world: PhantomData,
        }
    }
}

impl<W: NestedWorld> StateInitializers<W> {
    /// Adds an initializer to the list of initializers that run when `W` is inserted.
    ///
    /// Stores a [`Weak`] reference so the initializer stops running when the last [`Arc`]
    /// storing `pending` is dropped.
    fn add<P: SystemParam + 'static>(&mut self, pending: &Arc<Mutex<PendingSystemStates<P>>>) {
        self.initializers.push(Box::new(Arc::downgrade(pending)));
    }
}

/// An observer that initializes the [`SystemState`] for every [`Inside`] and [`InsideEach`] system parameter
/// accessing the nested world stored by `W` when `W` is inserted.
fn initialize_states<W: NestedWorld>(
    insert: On<Insert<W>>,
    mut nested_worlds: Query<&mut W, Allow<Disabled>>,
    mut initializers: ResMut<StateInitializers<W>>,
) {
    let Ok(mut nested_world) = nested_worlds.get_mut(insert.entity) else {
        return;
    };
    // drop the initializers for removed system parameters
    initializers
        .initializers
        .retain(|initializer| initializer.initialize(nested_world.world_mut()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        entity::Entity,
        schedule::{IntoScheduleConfigs, Schedule},
        system::{
            Commands, IntoSystem, Local, RunSystemError, RunSystemOnce, ScheduleSystem, System,
        },
    };
    use alloc::string::ToString;
    use bevy_ecs_macros::Component;

    #[derive(Resource, NestedWorld)]
    struct TestWorld(World);

    #[derive(Component, NestedWorld)]
    struct TestEntityWorld(World);

    #[derive(Resource)]
    struct ResA;

    #[derive(Resource)]
    struct ResB(usize);

    #[derive(Resource, Default)]
    struct InitializationCount(usize);

    struct Counter;

    impl FromWorld for Counter {
        fn from_world(world: &mut World) -> Self {
            world.resource_mut::<InitializationCount>().0 += 1;
            Counter
        }
    }

    fn run_system<Marker, S: IntoScheduleConfigs<ScheduleSystem, Marker>>(
        world: &mut World,
        system: S,
    ) {
        let mut schedule = Schedule::default();
        schedule.add_systems(system);
        schedule.run(world);
    }

    fn initialization_count(world: &World) -> usize {
        world
            .resource::<TestWorld>()
            .0
            .resource::<InitializationCount>()
            .0
    }

    fn entity_initialization_count(world: &World, entity: Entity) -> usize {
        world
            .get::<TestEntityWorld>(entity)
            .unwrap()
            .0
            .resource::<InitializationCount>()
            .0
    }

    #[test]
    fn shared_nested_world() {
        fn sys(_: Inside<TestWorld, Res<ResA>>) {}

        let mut world = World::new();

        let mut nested_world = World::new();
        nested_world.insert_resource(ResA);
        world.insert_resource(TestWorld(nested_world));

        run_system(&mut world, sys);
    }

    #[test]
    fn run_after_insertion() {
        fn sys_a(_: Inside<TestWorld, Res<ResA>>) {}
        fn sys_b(_: Inside<TestWorld, Res<ResA>>) {}

        let mut world = World::new();

        let mut schedule = Schedule::default();
        schedule.add_systems((sys_a, sys_b));
        schedule.initialize(&mut world).unwrap();

        let mut nested_world = World::new();
        nested_world.insert_resource(ResA);
        world.insert_resource(TestWorld(nested_world));

        schedule.run(&mut world);
    }

    #[test]
    fn reinserted_world_keeps_state() {
        fn sys(_: Inside<TestWorld, Local<Counter>>) {}

        let mut world = World::new();

        let mut schedule = Schedule::default();
        schedule.add_systems(sys);

        let mut nested_world = World::new();
        nested_world.init_resource::<InitializationCount>();
        world.insert_resource(TestWorld(nested_world));

        schedule.run(&mut world);
        assert_eq!(initialization_count(&world), 1);

        let nested_world = world.remove_resource::<TestWorld>().unwrap();
        world.insert_resource(nested_world);

        schedule.run(&mut world);
        assert_eq!(initialization_count(&world), 1);
    }

    #[test]
    fn replaced_world_initializes_state() {
        fn sys(_: Inside<TestWorld, Local<Counter>>) {}

        let mut world = World::new();

        let mut schedule = Schedule::default();
        schedule.add_systems(sys);

        let mut first_world = World::new();
        first_world.init_resource::<InitializationCount>();
        world.insert_resource(TestWorld(first_world));

        schedule.run(&mut world);

        let mut second_world = World::new();
        second_world.init_resource::<InitializationCount>();
        world.insert_resource(TestWorld(second_world));

        schedule.run(&mut world);
        assert_eq!(initialization_count(&world), 1);
    }

    #[test]
    fn reinserted_after_replacement_initializes_state() {
        fn sys(_: Inside<TestWorld, Local<Counter>>) {}

        let mut world = World::new();

        let mut schedule = Schedule::default();
        schedule.add_systems(sys);

        let mut first_world = World::new();
        first_world.init_resource::<InitializationCount>();
        world.insert_resource(TestWorld(first_world));

        schedule.run(&mut world);

        let first_world = world.remove_resource::<TestWorld>().unwrap();
        let mut second_world = World::new();
        second_world.init_resource::<InitializationCount>();
        world.insert_resource(TestWorld(second_world));

        schedule.run(&mut world);

        world.insert_resource(first_world);

        schedule.run(&mut world);
        assert_eq!(initialization_count(&world), 2);
    }

    #[test]
    fn missing_world_is_invalid() {
        fn sys(_: Inside<TestWorld, Res<ResA>>) {}

        let mut world = World::new();
        let result = world.run_system_once(sys);

        assert!(matches!(result, Err(RunSystemError::Failed { .. })));

        let expected = "Resource does not exist";
        let actual = result.unwrap_err().to_string();

        assert!(
            actual.contains(expected),
            "Expected error message to contain `{}` but got `{}`",
            expected,
            actual
        );
    }

    #[test]
    fn replaced_in_place_is_invalid() {
        fn sys(_: Inside<TestWorld, Res<ResA>>) {}

        let mut world = World::new();

        let mut nested_world = World::new();
        nested_world.insert_resource(ResA);
        world.insert_resource(TestWorld(nested_world));

        let mut system = IntoSystem::into_system(sys);
        system.initialize(&mut world);
        system.run((), &mut world).unwrap();

        let mut replacement = World::new();
        replacement.insert_resource(ResA);
        world.resource_mut::<TestWorld>().0 = replacement;

        let result = system.run((), &mut world);
        assert!(matches!(result, Err(RunSystemError::Failed { .. })));
    }

    #[test]
    #[should_panic = "error[B0002]"]
    fn conflicts_with_mutable_access() {
        fn sys(_: Inside<TestWorld, Res<ResA>>, _: ResMut<TestWorld>) {}

        let mut world = World::new();

        run_system(&mut world, sys);
    }

    #[test]
    fn mutable_nested_world() {
        fn sys(mut res: InsideMut<TestWorld, ResMut<ResB>>) {
            res.0 += 1;
        }

        let mut world = World::new();

        let mut nested_world = World::new();
        nested_world.insert_resource(ResB(0));
        world.insert_resource(TestWorld(nested_world));

        run_system(&mut world, sys);

        assert_eq!(world.resource::<TestWorld>().0.resource::<ResB>().0, 1);
    }

    #[test]
    fn mutable_reinserted_world_keeps_state() {
        fn sys(_: InsideMut<TestWorld, Local<Counter>>) {}

        let mut world = World::new();

        let mut schedule = Schedule::default();
        schedule.add_systems(sys);

        let mut nested_world = World::new();
        nested_world.init_resource::<InitializationCount>();
        world.insert_resource(TestWorld(nested_world));

        schedule.run(&mut world);
        assert_eq!(initialization_count(&world), 1);

        let nested_world = world.remove_resource::<TestWorld>().unwrap();
        world.insert_resource(nested_world);

        schedule.run(&mut world);
        assert_eq!(initialization_count(&world), 1);
    }

    #[test]
    fn deferred_mutations_applied_before_dependents() {
        fn sys_a(mut commands: InsideMut<TestWorld, Commands>) {
            commands.insert_resource(ResA);
        }
        fn sys_b(_: Inside<TestWorld, Res<ResA>>) {}

        let mut world = World::new();
        world.insert_resource(TestWorld(World::new()));

        run_system(&mut world, (sys_a, sys_b).chain());
    }

    #[test]
    #[should_panic = "was removed or replaced before the deferred mutations"]
    fn removed_world_with_deferred_mutations_errors() {
        fn sys(mut commands: InsideMut<TestWorld, Commands>) {
            commands.insert_resource(ResA);
        }

        let mut world = World::new();
        world.insert_resource(TestWorld(World::new()));

        let mut system = IntoSystem::into_system(sys);
        system.initialize(&mut world);
        system
            .run_without_applying_deferred((), &mut world)
            .unwrap();

        world.remove_resource::<TestWorld>();
        system.apply_deferred(&mut world);
    }

    #[test]
    #[should_panic = "error[B0002]"]
    fn mutable_conflicts_with_shared_access() {
        fn sys(_: InsideMut<TestWorld, Res<ResA>>, _: Res<TestWorld>) {}

        let mut world = World::new();

        run_system(&mut world, sys);
    }

    #[test]
    fn shared_nested_worlds() {
        fn sys(worlds: InsideEach<TestEntityWorld, Res<ResB>>) {
            assert_eq!(worlds.iter().map(|res| res.0).sum::<usize>(), 3);
        }

        let mut world = World::new();

        for value in [1, 2] {
            let mut nested_world = World::new();
            nested_world.insert_resource(ResB(value));
            world.spawn(TestEntityWorld(nested_world));
        }

        run_system(&mut world, sys);
    }

    #[test]
    fn worlds_run_after_insertion() {
        fn sys(_: InsideEach<TestEntityWorld, Res<ResA>>) {}

        let mut world = World::new();

        let mut schedule = Schedule::default();
        schedule.add_systems(sys);
        schedule.initialize(&mut world).unwrap();

        let mut nested_world = World::new();
        nested_world.insert_resource(ResA);
        world.spawn(TestEntityWorld(nested_world));

        schedule.run(&mut world);
    }

    #[test]
    fn missing_worlds_are_valid() {
        fn sys(_: InsideEach<TestEntityWorld, Res<ResA>>) {}

        let mut world = World::new();
        let result = world.run_system_once(sys);

        assert!(result.is_ok());
    }

    #[test]
    fn partially_invalid_worlds_are_invalid() {
        fn sys(_: InsideEach<TestEntityWorld, Res<ResA>>) {}

        let mut world = World::new();

        let mut valid_world = World::new();
        valid_world.insert_resource(ResA);
        world.spawn(TestEntityWorld(valid_world));
        world.spawn(TestEntityWorld(World::new()));

        let result = world.run_system_once(sys);
        assert!(matches!(result, Err(RunSystemError::Failed { .. })));
    }

    #[test]
    fn removed_worlds_drop_state() {
        fn sys(_: InsideEach<TestEntityWorld, Local<Counter>>) {}

        let mut world = World::new();

        let mut schedule = Schedule::default();
        schedule.add_systems(sys);

        let mut nested_world = World::new();
        nested_world.init_resource::<InitializationCount>();
        let entity = world.spawn(TestEntityWorld(nested_world)).id();

        schedule.run(&mut world);

        let nested_world = world.entity_mut(entity).take::<TestEntityWorld>().unwrap();
        schedule.run(&mut world);

        world.entity_mut(entity).insert(nested_world);
        schedule.run(&mut world);
        assert_eq!(entity_initialization_count(&world, entity), 2);
    }

    #[test]
    fn disabled_worlds_keep_state() {
        fn sys(_: InsideEach<TestEntityWorld, Local<Counter>>) {}

        let mut world = World::new();

        let mut schedule = Schedule::default();
        schedule.add_systems(sys);

        let mut nested_world = World::new();
        nested_world.init_resource::<InitializationCount>();
        let entity = world.spawn(TestEntityWorld(nested_world)).id();

        schedule.run(&mut world);

        world.entity_mut(entity).insert(Disabled);
        schedule.run(&mut world);

        world.entity_mut(entity).remove::<Disabled>();
        schedule.run(&mut world);
        assert_eq!(entity_initialization_count(&world, entity), 1);
    }

    #[test]
    fn disabled_worlds_are_skipped() {
        fn sys(_: InsideEach<TestEntityWorld, Res<ResA>>) {}

        let mut world = World::new();

        let mut valid_world = World::new();
        valid_world.insert_resource(ResA);
        world.spawn(TestEntityWorld(valid_world));
        world.spawn((TestEntityWorld(World::new()), Disabled));

        run_system(&mut world, sys);
    }

    #[test]
    fn spawned_disabled_worlds_are_initialized() {
        fn sys(_: InsideEach<TestEntityWorld, Res<ResA>>) {}

        let mut world = World::new();

        let mut schedule = Schedule::default();
        schedule.add_systems(sys);
        schedule.initialize(&mut world).unwrap();

        let mut nested_world = World::new();
        nested_world.insert_resource(ResA);
        let entity = world.spawn((TestEntityWorld(nested_world), Disabled)).id();

        schedule.run(&mut world);

        world.entity_mut(entity).remove::<Disabled>();
        schedule.run(&mut world);
    }

    #[test]
    #[should_panic = "error[B0001]"]
    fn worlds_conflict_with_mutable_access() {
        fn sys(_: InsideEach<TestEntityWorld, Res<ResA>>, _: Query<&mut TestEntityWorld>) {}

        let mut world = World::new();

        run_system(&mut world, sys);
    }

    #[test]
    fn mutable_nested_worlds() {
        fn sys(mut worlds: InsideEachMut<TestEntityWorld, ResMut<ResB>>) {
            for res in worlds.iter_mut() {
                res.0 += 1;
            }
        }

        let mut world = World::new();

        for _ in 0..2 {
            let mut nested_world = World::new();
            nested_world.insert_resource(ResB(0));
            world.spawn(TestEntityWorld(nested_world));
        }

        run_system(&mut world, sys);

        let mut nested_worlds = world.query::<&TestEntityWorld>();
        assert!(nested_worlds
            .iter(&world)
            .all(|nested_world| nested_world.0.resource::<ResB>().0 == 1));
    }

    #[test]
    fn deferred_mutations_applied_to_worlds_before_dependents() {
        fn sys_a(mut worlds: InsideEachMut<TestEntityWorld, Commands>) {
            for commands in worlds.iter_mut() {
                commands.insert_resource(ResA);
            }
        }
        fn sys_b(_: InsideEach<TestEntityWorld, Res<ResA>>) {}

        let mut world = World::new();
        world.spawn(TestEntityWorld(World::new()));
        world.spawn(TestEntityWorld(World::new()));

        run_system(&mut world, (sys_a, sys_b).chain());
    }

    #[test]
    fn deferred_mutations_from_repeated_runs_are_applied_to_worlds() {
        fn sys(mut worlds: InsideEachMut<TestEntityWorld, Commands>) {
            for commands in worlds.iter_mut() {
                commands.insert_resource(ResA);
            }
        }

        let mut world = World::new();
        world.spawn(TestEntityWorld(World::new()));

        let mut system = IntoSystem::into_system(sys);
        system.initialize(&mut world);
        system
            .run_without_applying_deferred((), &mut world)
            .unwrap();
        system
            .run_without_applying_deferred((), &mut world)
            .unwrap();

        system.apply_deferred(&mut world);
    }

    #[test]
    #[should_panic = "was removed or replaced before the deferred mutations"]
    fn removed_worlds_with_deferred_mutations_errors() {
        fn sys(mut worlds: InsideEachMut<TestEntityWorld, Commands>) {
            for commands in worlds.iter_mut() {
                commands.insert_resource(ResA);
            }
        }

        let mut world = World::new();
        let entity = world.spawn(TestEntityWorld(World::new())).id();

        let mut system = IntoSystem::into_system(sys);
        system.initialize(&mut world);
        system
            .run_without_applying_deferred((), &mut world)
            .unwrap();

        world.despawn(entity);
        system.apply_deferred(&mut world);
    }

    #[test]
    #[should_panic = "error[B0001]"]
    fn mutable_worlds_conflict_with_shared_access() {
        fn sys(_: InsideEachMut<TestEntityWorld, Res<ResA>>, _: Query<&TestEntityWorld>) {}

        let mut world = World::new();

        run_system(&mut world, sys);
    }
}
