use alloc::{boxed::Box, vec::Vec};
use bevy_platform::sync::{Arc, Mutex, Weak};
use bevy_utils::DebugName;
use core::{
    marker::PhantomData,
    ops::{Deref, DerefMut},
};
use std::format;

use crate::{
    change_detection::{DetectChangesMut, Tick},
    error::{BevyError, ErrorContext},
    lifecycle::Insert,
    observer::On,
    resource::Resource,
    system::{
        ReadOnlySystemParam, Res, ResMut, SystemAccess, SystemMeta, SystemParam, SystemParamItem,
        SystemParamValidationError, SystemState,
    },
    world::{
        unsafe_world_cell::UnsafeWorldCell, DeferredWorld, FromWorld, NestedWorld, World, WorldId,
    },
};

/// A [`SystemParam`] that gives shared access to a [singleton world].
///
/// Applies the system parameter `P` to the world stored by the [`NestedWorld`] resource `R`.
/// If you need mutable access, use [`InsideMut`] instead.
///
/// This [`SystemParam`] fails validation if `R` doesn't exist or if `P` fails validation in the
/// nested world. This will cause a panic. To skip this system without panicking when the world is missing,
/// use [`If<Inside<W, P>>`](crate::system::If).
///
/// Use [`Option<Inside<W, P>>`] instead if the world might not always exist
/// and you want to handle that case yourself.
///
/// Deferred mutations queued by `P`, such as [`Commands`](crate::system::Commands), are not applied.
/// Use [`InsideMut`] to apply them to the nested world.
///
/// [singleton world]: crate::world::NestedWorld#singleton-worlds
/// [`NestedWorld`]: crate::world::NestedWorld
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
    pending: Arc<Mutex<PendingSystemState<P>>>,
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
// only reached through `&R`, so every nested world access is covered by that read access.
unsafe impl<W, P> SystemParam for Inside<'_, '_, W, P>
where
    W: Resource + NestedWorld,
    P: ReadOnlySystemParam,
{
    type State = InsideState<W, P>;
    type Item<'w, 's> = Inside<'w, 's, W, P>;

    fn init_state(world: &mut World) -> Self::State {
        let mut pending = PendingSystemState::default();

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

        // take the state initialized for the nested world
        if !state
            .state
            .as_ref()
            .is_some_and(|state| state.matches_world(world_id))
        {
            state.state = state.pending.lock().unwrap().take();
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
/// Applies the system parameter `P` to the world stored by the [`NestedWorld`] resource `R`.
/// If you need shared access, use [`Inside`] instead.
///
/// This [`SystemParam`] fails validation if `R` doesn't exist or if `P` fails validation in the
/// nested world. This will cause a panic. To skip this system without panicking when the world is missing,
/// use [`If<InsideMut<W, P>>`](crate::system::If).
///
/// Use [`Option<InsideMut<W, P>>`] instead if the world might not always exist
/// and you want to handle that case yourself.
///
/// Deferred mutations queued by `P`, such as [`Commands`](crate::system::Commands), are applied to
/// the nested world at the next sync point. If `R` was removed or replaced before then, the mutations
/// are discarded and an error is passed to the [fallback error handler].
///
/// If the nested world doesn't exist when the system is initialized, the system is assumed to queue
/// deferred mutations, which can add sync points after it and reduce parallelism. Insert `R` before
/// the system first runs for the best performance.
///
/// [singleton world]: crate::world::NestedWorld#singleton-worlds
/// [`NestedWorld`]: crate::world::NestedWorld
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

        // apply the deferred mutations if `R` still stores the world they were queued for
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

/// A temporary storage for system state initialized by `init_state`, or by an observer when the
/// nested world is inserted.
///
/// The system `state` is taken when `get_param` is called, allowing systems to run immediately
/// after the nested world is inserted.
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

/// A trait for initializing system state for a nested world.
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
struct StateInitializers<W: NestedWorld> {
    initializers: Vec<Box<dyn InitializeState>>,
    _world: PhantomData<W>,
}

impl<W: NestedWorld + Resource> FromWorld for StateInitializers<W> {
    fn from_world(world: &mut World) -> Self {
        world.add_observer(initialize_states::<W>);
        Self {
            initializers: Vec::new(),
            _world: PhantomData,
        }
    }
}

impl<W: NestedWorld> StateInitializers<W> {
    /// Adds initializer for `pending` to the list of initializers that run when `R` is inserted.
    ///
    /// Stores a [`Weak`] reference so the initializer stops running when the last [`Arc`]
    /// storing `pending` is dropped.
    fn add<P: SystemParam + 'static>(&mut self, pending: &Arc<Mutex<PendingSystemState<P>>>) {
        self.initializers.push(Box::new(Arc::downgrade(pending)));
    }
}

/// An observer that initializes the [`SystemState`] for every [`Inside`] system parameter
/// accessing the nested world stored by `R` when `R` is inserted.
fn initialize_states<W: NestedWorld + Resource>(
    _insert: On<Insert<W>>,
    mut world: ResMut<W>,
    mut initializers: ResMut<StateInitializers<W>>,
) {
    // drop the initializers for removed system parameters
    initializers
        .initializers
        .retain(|initializer| initializer.initialize(world.world_mut()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        schedule::{IntoScheduleConfigs, Schedule},
        system::{
            Commands, IntoSystem, Local, RunSystemError, RunSystemOnce, ScheduleSystem, System,
        },
    };
    use alloc::string::ToString;

    #[derive(Resource)]
    struct TestWorld(World);

    impl NestedWorld for TestWorld {
        fn world(&self) -> &World {
            &self.0
        }
        fn world_mut(&mut self) -> &mut World {
            &mut self.0
        }
    }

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
}
