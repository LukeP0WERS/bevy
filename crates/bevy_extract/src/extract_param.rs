use bevy_ecs::system::Inside;

use crate::MainWorld;

/// A helper for accessing [`MainWorld`] content using a system parameter.
///
/// This is a type alias for [`Inside`] that applies the contained [`SystemParam`] to the [`World`]
/// contained in [`MainWorld`]. This parameter only works for systems run during the [`ExtractSchedule`].
///
/// ## Context
///
/// [`ExtractSchedule`] is used to extract (move) data from the simulation world ([`MainWorld`]) to the
/// sub world.
/// This design is used to allow performing calculations related to a prior frame at the same
/// time as the next frame is simulated, which increases throughput (FPS).
///
/// [`Extract`] is used to get data from the main world during [`ExtractSchedule`].
///
/// ## Examples
///
/// ```
/// use bevy_ecs::prelude::*;
/// use bevy_extract::Extract;
/// use bevy_extract::sync_world::SubEntity;
/// use bevy_derive::AppLabel;
/// # #[derive(AppLabel, Debug, Hash, PartialEq, Eq, Clone, Default, Copy)]
/// # struct ExtractApp;
/// # #[derive(Component)]
/// // Do make sure to sync the cloud entities before extracting them.
/// # struct Cloud;
/// fn extract_clouds(mut commands: Commands, clouds: Extract<Query<SubEntity<ExtractApp>, With<Cloud>>>) {
///     for cloud in &clouds {
///         commands.entity(cloud).insert(Cloud);
///     }
/// }
/// ```
///
/// [`ExtractSchedule`]: crate::ExtractSchedule
/// [`SystemParam`]: bevy_ecs::system::SystemParam
/// [`World`]: bevy_ecs::world::World
pub type Extract<'w, 's, P> = Inside<'w, 's, MainWorld, P>;
