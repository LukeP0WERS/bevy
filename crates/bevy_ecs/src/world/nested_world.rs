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
/// #[derive(Resource, NestedWorld)]
/// pub struct GameWorld (World);
/// 
/// fn read_game_time(transforms: Inside<GameWorld, Res<Time>>) { ... }
/// fn pause_game(time: InsideMut<GameWorld, ResMut<Time<Virtual>>>) { ... }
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
/// #[derive(Component, NestedWorld)]
/// pub struct SimulationWorld (World);
/// 
/// fn read_simulation_times(scenes: InsideEach<SimulationWorld, Res<Time>>) { ... }
/// fn pause_simulations(mut scenes: InsideEachMut<SimulationWorld, ResMut<Time<Virtual>>>) { ... }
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
