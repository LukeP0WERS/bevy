//! Definitions for [`NestedWorld`] reflection.
//! This allows accessing the world stored by a [`NestedWorld`] whose type is only known at runtime.
//!
//! # Architecture
//!
//! See the module doc for [`reflect::component`](`crate::reflect::component`).

use crate::{
    change_detection::Mut,
    reflect::ReflectComponent,
    world::{FilteredEntityMut, FilteredEntityRef, NestedWorld, World},
};
use bevy_reflect::{CreateTypeData, Reflect, TypePath, TypeRegistration};

/// A struct used to operate on the reflected [`NestedWorld`] trait of a type.
///
/// A [`ReflectNestedWorld`] for type `T` can be obtained via
/// [`bevy_reflect::TypeRegistration::data`].
#[derive(Clone)]
pub struct ReflectNestedWorld {
    world: for<'w> fn(FilteredEntityRef<'w, '_>) -> Option<&'w World>,
    world_mut: for<'w> fn(FilteredEntityMut<'w, '_>) -> Option<Mut<'w, World>>,
}

impl ReflectNestedWorld {
    /// Gets the world stored by this [`NestedWorld`] type on the entity like
    /// [`world()`](NestedWorld::world).
    pub fn world<'w, 's>(&self, entity: impl Into<FilteredEntityRef<'w, 's>>) -> Option<&'w World> {
        (self.world)(entity.into())
    }

    /// Gets the world stored by this [`NestedWorld`] type on the entity as a mutable reference
    /// like [`world_mut()`](NestedWorld::world_mut).
    pub fn world_mut<'w, 's>(
        &self,
        entity: impl Into<FilteredEntityMut<'w, 's>>,
    ) -> Option<Mut<'w, World>> {
        (self.world_mut)(entity.into())
    }
}

impl<W: NestedWorld + Reflect + TypePath> CreateTypeData<W> for ReflectNestedWorld {
    fn create_type_data(_input: ()) -> Self {
        ReflectNestedWorld {
            world: |entity| entity.get::<W>().map(NestedWorld::world),
            world_mut: |entity| {
                entity
                    .into_mut::<W>()
                    .map(|nested| nested.map_unchanged(NestedWorld::world_mut))
            },
        }
    }

    fn insert_dependencies(type_registration: &mut TypeRegistration) {
        type_registration.register_type_data::<ReflectComponent, W>();
    }
}
