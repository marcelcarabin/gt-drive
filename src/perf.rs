//! Web (WebGL2) render-side performance fixes that need a hook into Bevy's render world.

use bevy::prelude::*;
use bevy::render::mesh::allocator::allocate_and_free_meshes;
use bevy::render::mesh::{MeshMetadataFallbackMesh, RenderMesh};
use bevy::render::render_asset::ExtractedAssets;
use bevy::render::{Render, RenderApp, RenderSystems};

/// Drop `final_aabb` from freshly extracted meshes before the mesh allocator sees them.
///
/// Bevy fills `final_aabb` (in `Mesh::take_gpu_data`) for every RENDER_WORLD-only mesh, which is all
/// of ours. The allocator then gives each such mesh a private metadata uniform buffer on WebGL
/// (no storage buffers), and `prepare_mesh_bind_groups` creates 3 bind groups per metadata slab
/// EVERY frame (~14% of the main thread while driving). The AABB is only read by the shader when
/// positions are compressed (`Mesh::with_compressed_positions`), which this game never uses, so clearing it is
/// free: no metadata slab, no bind groups, and no main-world mesh copy to keep (zero memory cost).
pub fn plugin(app: &mut App) {
    let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
    render_app.add_systems(Render, strip_mesh_metadata.in_set(RenderSystems::PrepareAssets).before(allocate_and_free_meshes));
}

fn strip_mesh_metadata(mut extracted: ResMut<ExtractedAssets<RenderMesh>>, fallback: Res<MeshMetadataFallbackMesh>) {
    // Bevy keeps one shared metadata buffer, built from this mesh, for every mesh without metadata; it must keep its AABB.
    let keep = fallback.0.id();
    for (id, mesh) in extracted.extracted.iter_mut() {
        if *id != keep {
            mesh.final_aabb = None;
        }
    }
}
