use core::marker::PhantomData;
use std::boxed::Box;

use bevy_ecs_macros::Component;

use crate::world::World;

bevy_ecs::define_label!(
    /// A strongly-typed class of labels used to identify a [`ChildWorld`].
    /// A [`WorldLabel`] should not be an enum.
    WorldLabel,
);

/// Stores a child world for the world that contains this entity.
#[derive(Component)]
pub struct ChildWorld<L: WorldLabel> {
    world: Option<Box<World>>,
    _label: PhantomData<L>,
}

impl<L: WorldLabel> ChildWorld<L> {
    /// Constructs a new [`ChildWorld`] with the `world` provided. 
    pub fn new(world: World) -> Self {
        Self {
            world: Some(Box::new(world)),
            _label: PhantomData,
        }
    }

    /// Returns a reference to the world stored by [`ChildWorld`], or `None` if the world
    /// has been moved to another thread.
    pub fn get(&self) -> Option<&World> {
        self.world.as_deref()
    }

    /// Returns a mutable reference to the world stored by [`ChildWorld`], or `None` if the
    /// world has been moved to another thread.
    pub fn get_mut(&mut self) -> Option<&mut World> {
        self.world.as_deref_mut()
    }
}