use crate::{
    component::{Component, Mutable},
    world::World,
};

/// A [`Component`] that stores a [`World`] inside another world.
///
/// A [`NestedWorld`] must be removed before it can be moved to another thread. While it's removed,
/// [`Inside`] and [`InsideMut`] will fail validation.
///
/// # Singleton worlds
/// [`NestedWorld`] can be implemented for a [`Resource`] to guarantee a [`World`] only stores one world of that type.
///
/// You can access data from singleton worlds in systems using the [`Inside`] and [`InsideMut`] system parameters.
///
/// ```
/// # use bevy_ecs::prelude::*;
/// use bevy_ecs::{system::{Inside, InsideMut}, world::NestedWorld};
///
/// #[derive(Resource, NestedWorld)]
/// pub struct GameWorld(World);
///
/// #[derive(Resource)]
/// struct Score(u32);
///
/// fn read_score(score: Inside<GameWorld, Res<Score>>) {
///     assert_eq!(score.0, 10);
/// }
///
/// fn reset_score(mut score: InsideMut<GameWorld, ResMut<Score>>) {
///     assert_eq!(score.0, 10);
///     score.0 = 0;
///     assert_eq!(score.0, 0);
/// }
/// # let mut game_world = World::new();
/// # game_world.insert_resource(Score(10));
/// # let mut world = World::new();
/// # world.insert_resource(GameWorld(game_world));
/// # let mut schedule = Schedule::default();
/// # schedule.add_systems((read_score, reset_score).chain());
/// # schedule.run(&mut world);
/// ```
///
/// # Many worlds
/// [`NestedWorld`] can be implemented for a [`Component`] to store a separate world on every entity
/// with the component.
///
/// When multiple worlds of a single type need to be accessed in a system, you can use the
/// [`InsideEach`] and [`InsideEachMut`] system parameters to iterate over each world.
///
/// ```
/// # use bevy_ecs::prelude::*;
/// use bevy_ecs::{system::{InsideEach, InsideEachMut}, world::NestedWorld};
///
/// #[derive(Component, NestedWorld)]
/// pub struct SimulationWorld(World);
///
/// #[derive(Resource)]
/// struct Counter(u32);
///
/// fn read_counters(simulations: InsideEach<SimulationWorld, Res<Counter>>) {
///     for counter in simulations.iter() {
///         assert_eq!(counter.0, 0);
///     }
/// }
///
/// fn increment_counters(mut simulations: InsideEachMut<SimulationWorld, ResMut<Counter>>) {
///     for mut counter in simulations.iter_mut() {
///         assert_eq!(counter.0, 0);
///         counter.0 += 1;
///         assert_eq!(counter.0, 1);
///     }
/// }
/// # let mut world = World::new();
/// # for _ in 0..2 {
/// #     let mut simulation_world = World::new();
/// #     simulation_world.insert_resource(Counter(0));
/// #     world.spawn(SimulationWorld(simulation_world));
/// # }
/// # let mut schedule = Schedule::default();
/// # schedule.add_systems((read_counters, increment_counters).chain());
/// # schedule.run(&mut world);
/// ```
///
/// # Derive
///
/// This trait can be derived with the [`NestedWorld`](derive@crate::world::NestedWorld) macro.
/// For single-field structs, the implementation automatically uses that field.
/// For multi-field structs, you must specify which field to use with the `#[world]` attribute.
///
/// ```
/// # use bevy_ecs::prelude::*;
/// use bevy_ecs::world::NestedWorld;
///
/// #[derive(Resource, NestedWorld)]
/// pub struct GameWorld {
///     #[world]
///     world: World,
///     name: String,
/// }
/// ```
///
/// [`Resource`]: crate::resource::Resource
/// [`Inside`]: crate::system::Inside
/// [`InsideMut`]: crate::system::InsideMut
pub trait NestedWorld: Component<Mutability = Mutable> {
    /// Returns a reference to the nested world stored by the component.
    fn world(&self) -> &World;
    /// Returns a mutable reference to the nested world stored by the component.
    ///
    /// If the world is replaced through this reference, systems using [`Inside`] will fail validation.
    /// To replace a nested world, insert a new component instead.
    fn world_mut(&mut self) -> &mut World;
}
