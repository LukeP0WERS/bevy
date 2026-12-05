use crate::{
    component::{Component, Mutable},
    world::World,
};

/// A [`Component`] that stores a [`World`] inside another world.
///
/// An [`InnerWorld`] must be removed before it can be moved to another thread. While it's removed,
/// [`Inside`] and [`InsideMut`] will fail validation.
///
/// # Singleton worlds
/// [`InnerWorld`] can be implemented for a [`Resource`] to guarantee only one world of that type exists.
///
/// You can access data from singleton worlds in systems using the [`Inside`] and [`InsideMut`] system parameters.
///
/// ```
/// #[derive(Resource, InnerWorld)]
/// pub struct GameWorld (World);
/// ```
///
/// # Many worlds
/// [`InnerWorld`] can be implemented for a [`Component`] to store a separate world on every entity
/// with the component.
///
/// When multiple worlds of a single type need to be accessed in a system, you can use the
/// [`InsideEach`] and [`InsideEachMut`] system parameters to iterate over each world.
///
/// ```
/// #[derive(Component, InnerWorld)]
/// pub struct SimulationWorld (World);
/// ```
///
/// [`Resource`]: crate::resource::Resource
/// [`Inside`]: crate::system::Inside
pub trait InnerWorld: Component<Mutability = Mutable> {
    /// Returns a reference to the inner world stored by the component.
    fn world(&self) -> &World;
    /// Returns a mutable reference to the inner world stored by the component.
    fn world_mut(&mut self) -> &mut World;
}
