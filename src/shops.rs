//! Two real shops of Moșnița Veche, built as 3D buildings: the Lidl supermarket on Drumul
//! Boilor and the little village grocery "LA MĂDĂU MIXT" beside Strada Mare.
//!
//! Each shop is laid out axis-aligned in its own local frame and then turned into place by a
//! single rotated parent entity: local +X runs along the building's length, local +Z across
//! its depth, local +Y up, with the base sitting on the road top.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

// ---------------------------------------------------------------- small font

/// A crude five-by-seven block font for the few glyphs the signs need. Row 0 is the top.
fn glyph(ch: char) -> [[u8; 5]; 7] {
    match ch {
        'A' | 'Ă' => [
            [0, 1, 1, 1, 0],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [1, 1, 1, 1, 1],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
        ],
        'D' => [
            [1, 1, 1, 1, 0],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [1, 1, 1, 1, 0],
        ],
        'I' => [
            [1, 1, 1, 1, 1],
            [0, 0, 1, 0, 0],
            [0, 0, 1, 0, 0],
            [0, 0, 1, 0, 0],
            [0, 0, 1, 0, 0],
            [0, 0, 1, 0, 0],
            [1, 1, 1, 1, 1],
        ],
        'L' => [
            [1, 0, 0, 0, 0],
            [1, 0, 0, 0, 0],
            [1, 0, 0, 0, 0],
            [1, 0, 0, 0, 0],
            [1, 0, 0, 0, 0],
            [1, 0, 0, 0, 0],
            [1, 1, 1, 1, 1],
        ],
        'M' => [
            [1, 0, 0, 0, 1],
            [1, 1, 0, 1, 1],
            [1, 0, 1, 0, 1],
            [1, 0, 1, 0, 1],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
        ],
        'T' => [
            [1, 1, 1, 1, 1],
            [0, 0, 1, 0, 0],
            [0, 0, 1, 0, 0],
            [0, 0, 1, 0, 0],
            [0, 0, 1, 0, 0],
            [0, 0, 1, 0, 0],
            [0, 0, 1, 0, 0],
        ],
        'U' => [
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [0, 1, 1, 1, 0],
        ],
        'X' => [
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
            [0, 1, 0, 1, 0],
            [0, 0, 1, 0, 0],
            [0, 1, 0, 1, 0],
            [1, 0, 0, 0, 1],
            [1, 0, 0, 0, 1],
        ],
        _ => [[0; 5]; 7],
    }
}

// ---------------------------------------------------------------- textures

/// A clamped, linear-filtered image built pixel by pixel.
fn image_from(w: u32, h: u32, buf: Vec<[u8; 4]>) -> Image {
    let data: Vec<u8> = buf.into_iter().flatten().collect();
    let mut img = Image::new_uninit(
        Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    img.data = Some(data);
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::ClampToEdge,
        address_mode_v: ImageAddressMode::ClampToEdge,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        ..default()
    });
    img
}

/// Stamps a line of block-font text, centred, onto a flat background.
fn sign_image(w: u32, h: u32, text: &str, bg: [u8; 4], fg: [u8; 4]) -> Image {
    let mut buf = vec![bg; (w * h) as usize];
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len() as i32;
    let advance = 6; // five columns plus a one-column gap
    let total = n * advance - 1; // glyph cells across the whole line
    let scale = (((w as i32) * 85 / 100) / total).max(1); // pixels per cell
    let text_w = total * scale;
    let text_h = 7 * scale;
    let ox = (w as i32 - text_w) / 2;
    let oy = (h as i32 - text_h) / 2;
    for (ci, &ch) in chars.iter().enumerate() {
        if ch == ' ' {
            continue;
        }
        let g = glyph(ch);
        for gy in 0..7i32 {
            for gx in 0..5i32 {
                if g[gy as usize][gx as usize] == 0 {
                    continue;
                }
                let px0 = ox + (ci as i32 * advance + gx) * scale;
                let py0 = oy + gy * scale;
                for dy in 0..scale {
                    for dx in 0..scale {
                        let (x, y) = (px0 + dx, py0 + dy);
                        if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
                            buf[(y as u32 * w + x as u32) as usize] = fg;
                        }
                    }
                }
            }
        }
    }
    image_from(w, h, buf)
}

/// The Lidl mark: blue field, a yellow disk with a red ring up top, "LIDL" in a white band.
fn lidl_image() -> Image {
    let (w, h) = (512u32, 512u32);
    let blue = [0, 80, 170, 255];
    let yellow = [255, 221, 0, 255];
    let red = [227, 30, 36, 255];
    let white = [255, 255, 255, 255];
    let dark_blue = [0, 60, 130, 255];
    // The lower white band carries the LIDL letters; build it first, then overlay the roundel.
    let band_top = (h as f32 * 0.70) as u32;
    let mut sign = sign_image(w, h, "LIDL", white, dark_blue);
    let letters = sign.data.take().unwrap();
    let mut buf = vec![blue; (w * h) as usize];
    let (cx, cy, r_yellow, r_red) = (w as f32 * 0.5, h as f32 * 0.33, w as f32 * 0.26, w as f32 * 0.30);
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if y >= band_top {
                // The white sign band with the dark-blue letters sampled from `sign`.
                let p = [letters[i * 4], letters[i * 4 + 1], letters[i * 4 + 2], 255];
                buf[i] = if p == [dark_blue[0], dark_blue[1], dark_blue[2], 255] { dark_blue } else { white };
                continue;
            }
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            buf[i] = if d <= r_yellow {
                yellow
            } else if d <= r_red {
                red
            } else {
                blue
            };
        }
    }
    image_from(w, h, buf)
}

/// A blue promo banner with a bold yellow stripe, the way Lidl's forecourt banners read.
fn promo_image() -> Image {
    let (w, h) = (256u32, 128u32);
    let blue = [0, 80, 170, 255];
    let yellow = [255, 221, 0, 255];
    let mut buf = vec![blue; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            if (h as f32 * 0.40) as u32 <= y && y < (h as f32 * 0.72) as u32 {
                buf[(y * w + x) as usize] = yellow;
            }
        }
    }
    image_from(w, h, buf)
}

// ---------------------------------------------------------------- helpers

/// A single flat-shaded triangle mesh from a list of triangles.
fn tri_mesh(tris: &[[Vec3; 3]]) -> Mesh {
    let mut pos = Vec::new();
    let mut nrm = Vec::new();
    let mut uv = Vec::new();
    let mut idx = Vec::new();
    for t in tris {
        let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
        let base = pos.len() as u32;
        for &p in t {
            pos.push([p.x, p.y, p.z]);
            nrm.push([n.x, n.y, n.z]);
            uv.push([0.0, 0.0]);
        }
        idx.extend_from_slice(&[base, base + 1, base + 2]);
    }
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, nrm)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uv)
        .with_inserted_indices(Indices::U32(idx))
}

// ---------------------------------------------------------------- build

pub fn build(mut commands: Commands, mut map: ResMut<crate::MapRes>, mut meshes: ResMut<Assets<Mesh>>, mut mats: ResMut<Assets<StandardMaterial>>, mut images: ResMut<Assets<Image>>) {
    let base = crate::car::layer_road_top();

    let solid = |mats: &mut Assets<StandardMaterial>, r: u8, g: u8, b: u8, rough: f32| {
        mats.add(StandardMaterial { base_color: Color::srgb_u8(r, g, b), perceptual_roughness: rough, ..default() })
    };

    // =============================================================== SHOP 1: LIDL
    {
        let center = Vec2::new(3785.9, 1899.5);
        let yaw = -0.232f32;
        let u = Vec2::new(0.973, 0.230); // local +X on the map
        let n = Vec2::new(-0.230, 0.973); // local +Z on the map
        let (hl, hd, height) = (26.8f32, 14.65f32, 7.0f32); // half length, half depth, wall height

        // Collision ring from the four body corners.
        let ring = vec![
            center + u * hl + n * hd,
            center + u * hl - n * hd,
            center - u * hl - n * hd,
            center - u * hl + n * hd,
        ];
        map.0.add_obstacle(ring, height);

        let wall = solid(&mut mats, 207, 207, 207, 0.85); // light grey #cfcfcf
        let parapet = solid(&mut mats, 120, 120, 122, 0.8);
        let blue = solid(&mut mats, 0, 80, 170, 0.6); // Lidl blue #0050aa
        let glass = mats.add(StandardMaterial { base_color: Color::srgb_u8(14, 32, 66), perceptual_roughness: 0.08, reflectance: 0.6, ..default() });
        let paver = solid(&mut mats, 58, 58, 61, 0.9); // #3a3a3d
        let line = solid(&mut mats, 235, 235, 235, 0.8);

        let logo_tex = images.add(lidl_image());
        let logo_mat = mats.add(StandardMaterial { base_color_texture: Some(logo_tex), perceptual_roughness: 0.6, ..default() });
        let promo_tex = images.add(promo_image());
        let promo_mat = mats.add(StandardMaterial { base_color_texture: Some(promo_tex), perceptual_roughness: 0.7, ..default() });

        let car_cols = [(32, 34, 40), (46, 30, 30), (30, 40, 36), (40, 40, 44), (24, 26, 34)];

        commands
            .spawn((Transform { translation: Vec3::new(center.x, base, center.y), rotation: Quat::from_rotation_y(yaw), ..default() }, Visibility::default()))
            .with_children(|p| {
                // Body and roof parapet.
                p.spawn((Mesh3d(meshes.add(Cuboid::new(53.6, height, 29.3).mesh())), MeshMaterial3d(wall.clone()), Transform::from_xyz(0.0, height / 2.0, 0.0)));
                p.spawn((Mesh3d(meshes.add(Cuboid::new(54.6, 0.6, 30.3).mesh())), MeshMaterial3d(parapet.clone()), Transform::from_xyz(0.0, height + 0.3, 0.0)));

                // Blue fascia band along the top of the front (-Z) wall.
                p.spawn((Mesh3d(meshes.add(Cuboid::new(53.6, 1.4, 0.3).mesh())), MeshMaterial3d(blue.clone()), Transform::from_xyz(0.0, height - 0.75, -hd - 0.15)));

                // Recessed glass entrance with a blue surround, centred on the front wall.
                p.spawn((Mesh3d(meshes.add(Cuboid::new(11.0, 5.0, 0.3).mesh())), MeshMaterial3d(blue.clone()), Transform::from_xyz(0.0, 2.6, -hd - 0.02)));
                p.spawn((Mesh3d(meshes.add(Cuboid::new(10.0, 4.0, 0.3).mesh())), MeshMaterial3d(glass.clone()), Transform::from_xyz(0.0, 2.1, -hd - 0.18)));

                // Promo banner left of the entrance.
                p.spawn((Mesh3d(meshes.add(Cuboid::new(9.0, 3.4, 0.2).mesh())), MeshMaterial3d(promo_mat.clone()), Transform::from_xyz(-17.0, 3.5, -hd - 0.16), NotShadowCaster));

                // The LIDL sign standing proud above the entrance, facing -Z.
                p.spawn((Mesh3d(meshes.add(Cuboid::new(9.0, 9.0, 0.4).mesh())), MeshMaterial3d(logo_mat.clone()), Transform::from_xyz(0.0, height + 4.0, -hd - 0.3)));

                // Forecourt slab reaching ~18 m toward the road (-Z).
                p.spawn((Mesh3d(meshes.add(Cuboid::new(60.0, 0.12, 18.0).mesh())), MeshMaterial3d(paver.clone()), Transform::from_xyz(0.0, 0.06, -hd - 9.0), NotShadowCaster));

                // White parking lines on the forecourt.
                for i in -3..=3 {
                    p.spawn((Mesh3d(meshes.add(Cuboid::new(0.18, 0.02, 5.0).mesh())), MeshMaterial3d(line.clone()), Transform::from_xyz(i as f32 * 3.0, 0.13, -hd - 6.0), NotShadowCaster));
                }

                // A few parked cars.
                for (i, &(r, g, b)) in car_cols.iter().enumerate() {
                    let m = solid(&mut mats, r, g, b, 0.3);
                    p.spawn((Mesh3d(meshes.add(Cuboid::new(4.4, 1.4, 1.8).mesh())), MeshMaterial3d(m), Transform::from_xyz(-6.0 + i as f32 * 3.0, 0.82, -hd - 6.0)));
                }

                // Trolley rack.
                let steel = solid(&mut mats, 150, 152, 158, 0.4);
                p.spawn((Mesh3d(meshes.add(Cuboid::new(3.0, 1.1, 1.2).mesh())), MeshMaterial3d(steel), Transform::from_xyz(18.0, 0.68, -hd - 4.0)));
            });
    }

    // =============================================================== SHOP 2: LA MĂDĂU
    {
        let point = Vec2::new(4371.6, 1603.4);
        let dir = Vec2::new(-0.929, 0.370); // along Strada Mare
        let perp = Vec2::new(0.370, 0.929); // across it, toward the open ground
        let center = point + perp * 9.0; // set back ~9 m off the road
        let yaw = (-dir.y).atan2(dir.x); // local +X along the road
        // Local +Z then maps to -perp on the map, i.e. back toward the road: the shopfront.
        let nmap = -perp; // world direction of local +Z
        let (hw, hdp, height) = (6.0f32, 4.0f32, 3.0f32);

        let ring = vec![
            center + dir * hw + nmap * hdp,
            center + dir * hw - nmap * hdp,
            center - dir * hw - nmap * hdp,
            center - dir * hw + nmap * hdp,
        ];
        map.0.add_obstacle(ring, height);

        let render = solid(&mut mats, 230, 217, 194, 0.9); // cream render #e6d9c2
        let plinth = solid(&mut mats, 122, 47, 42, 0.9); // oxblood #7a2f2a
        let roofm = solid(&mut mats, 181, 71, 46, 0.8); // terracotta #b5472e
        let white = solid(&mut mats, 240, 240, 236, 0.7);
        let glass = mats.add(StandardMaterial { base_color: Color::srgb_u8(20, 34, 48), perceptual_roughness: 0.08, reflectance: 0.6, ..default() });
        let concrete = solid(&mut mats, 180, 178, 170, 0.9);

        let sign_tex = images.add(sign_image(512, 96, "LA MADAU MIXT", [245, 245, 240, 255], [40, 36, 34, 255]));
        let sign_mat = mats.add(StandardMaterial { base_color_texture: Some(sign_tex), perceptual_roughness: 0.7, ..default() });

        // Hip-roof triangles in local space: base rectangle 13 x 9 with eaves, short ridge.
        let (ex, ez, ry, rx) = (6.5f32, 4.5f32, height + 1.8, 2.0f32);
        let eave = |sx: f32, sz: f32| Vec3::new(sx * ex, height, sz * ez);
        let (rl, rr) = (Vec3::new(-rx, ry, 0.0), Vec3::new(rx, ry, 0.0));
        let (ff, fb, bf, bb) = (eave(1.0, 1.0), eave(-1.0, 1.0), eave(1.0, -1.0), eave(-1.0, -1.0));
        let roof = tri_mesh(&[
            [fb, ff, rr], [fb, rr, rl], // front slope (+Z)
            [bf, bb, rl], [bf, rl, rr], // back slope (-Z)
            [bb, fb, rl],               // left hip (-X)
            [ff, bf, rr],               // right hip (+X)
        ]);

        commands
            .spawn((Transform { translation: Vec3::new(center.x, base, center.y), rotation: Quat::from_rotation_y(yaw), ..default() }, Visibility::default()))
            .with_children(|p| {
                // Walls, plinth, roof.
                p.spawn((Mesh3d(meshes.add(Cuboid::new(12.0, height, 8.0).mesh())), MeshMaterial3d(render.clone()), Transform::from_xyz(0.0, height / 2.0, 0.0)));
                p.spawn((Mesh3d(meshes.add(Cuboid::new(12.04, 0.5, 8.04).mesh())), MeshMaterial3d(plinth.clone()), Transform::from_xyz(0.0, 0.25, 0.0)));
                p.spawn((Mesh3d(meshes.add(roof)), MeshMaterial3d(roofm.clone()), Transform::IDENTITY));

                // Front wall (+Z, z = +4): window, door, sign.
                p.spawn((Mesh3d(meshes.add(Cuboid::new(2.0, 1.5, 0.12).mesh())), MeshMaterial3d(white.clone()), Transform::from_xyz(-2.6, 1.6, hdp + 0.02)));
                p.spawn((Mesh3d(meshes.add(Cuboid::new(1.7, 1.2, 0.14).mesh())), MeshMaterial3d(glass.clone()), Transform::from_xyz(-2.6, 1.6, hdp + 0.03)));
                p.spawn((Mesh3d(meshes.add(Cuboid::new(1.3, 2.2, 0.12).mesh())), MeshMaterial3d(white.clone()), Transform::from_xyz(2.2, 1.1, hdp + 0.02)));
                p.spawn((Mesh3d(meshes.add(Cuboid::new(1.0, 1.9, 0.14).mesh())), MeshMaterial3d(glass.clone()), Transform::from_xyz(2.2, 1.0, hdp + 0.03)));
                p.spawn((Mesh3d(meshes.add(Cuboid::new(6.0, 1.0, 0.1).mesh())), MeshMaterial3d(sign_mat.clone()), Transform::from_xyz(0.0, 2.6, hdp + 0.03)));

                // Small gravel forecourt in front, with a bin and a bicycle.
                p.spawn((Mesh3d(meshes.add(Cuboid::new(14.0, 0.08, 6.0).mesh())), MeshMaterial3d(concrete.clone()), Transform::from_xyz(0.0, 0.04, hdp + 3.0), NotShadowCaster));
                let dark = solid(&mut mats, 40, 44, 50, 0.5);
                p.spawn((Mesh3d(meshes.add(Cuboid::new(1.6, 1.0, 0.3).mesh())), MeshMaterial3d(dark.clone()), Transform::from_xyz(-4.0, 0.55, hdp + 2.0)));
                let bin = solid(&mut mats, 46, 72, 54, 0.6);
                p.spawn((Mesh3d(meshes.add(Cuboid::new(0.6, 1.0, 0.6).mesh())), MeshMaterial3d(bin), Transform::from_xyz(4.0, 0.54, hdp + 2.0)));
            });
    }
}
