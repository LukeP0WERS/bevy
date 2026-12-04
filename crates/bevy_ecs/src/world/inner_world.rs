use std::boxed::Box;

use crate::{component::{Component, Mutable}, world::World};

/// A trait for a component that provides access to it's [`InnerWorld`].
pub trait AsInnerWorld: Component<Mutability = Mutable> {
    /// Returns a reference to the inner world stored by the component.
    fn inner_world(&self) -> &InnerWorld;
    /// Returns a mutable reference to the inner world stored by the component.
    fn inner_world_mut(&mut self) -> &mut InnerWorld;
}

/// A [`World`] stored inside another world.
/// 
/// The [`InnerWorld`] may be empty if the stored world has been moved to another thread. While it's empty,
/// [`get`](Self::get) and [`get_mut`](Self::get_mut) will return `None`.
/// 
/// # Singleton worlds
/// [`InnerWorld`] can be stored by a [`Resource`] to guarantee only one world of that type exists in
/// the parent world.
/// 
/// You can access data from singleton worlds in systems using the [`Inside`] and [`InsideMut`] system parameters.
/// 
/// ```
/// #[derive(Resource, AsInnerWorld)]
/// pub struct GameWorld (InnerWorld);
/// ```
/// 
/// # Many worlds
/// [`InnerWorld`] can be stored by a [`Component`] to store a separate world on every entity with the component.
/// 
/// When multiple worlds of a single type need to be accessed in a system, you can use the
/// [`InsideEach`] and [`InsideEachMut`] system parameters to iterate over each world.
/// 
/// ```
/// #[derive(Component, AsInnerWorld)]
/// pub struct SimulationWorld (InnerWorld);
/// ```
/// 
/// # Parent worlds
/// 
/// The world that stores this world is referred to here as the parent world. However it is possible
/// for the parent world to be moved temporarily inside its child as the [`ParentWorld`] resource. This provides
/// read-only access to the parent while the child's systems are running (e.g. during extraction).
/// 
/// [`Resource`]: crate::resource::Resource
pub struct InnerWorld {
    world: Option<Box<World>>,
}

impl InnerWorld {
    /// Constructs a new [`InnerWorld`] to store `world`. 
    pub fn new(world: World) -> Self {
        Self {
            world: Some(Box::new(world)),
        }
    }

    /// Returns a reference to the stored world, or `None` if the world has been moved to another thread.
    pub fn get(&self) -> Option<&World> {
        self.world.as_deref()
    }

    /// Returns a mutable reference to the stored world, or `None` if the world has been moved to another thread.
    pub fn get_mut(&mut self) -> Option<&mut World> {
        self.world.as_deref_mut()
    }
}