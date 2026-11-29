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

/// Three tall arched niches with crude ochre/gold saint figures on pale plaster: the facade icons.
fn icons_image() -> Image {
    let (w, h) = (192u32, 256u32);
    let plaster = [224, 214, 190, 255];
    let frame = [150, 120, 70, 255];
    let ochre = [196, 150, 60, 255];
    let gold = [224, 190, 96, 255];
    let halo = [236, 214, 120, 255];
    let robe = [120, 70, 44, 255];
    let mut buf = vec![plaster; (w * h) as usize];
    let put = |buf: &mut Vec<[u8; 4]>, x: i32, y: i32, c: [u8; 4]| {
        if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
            buf[(y as u32 * w + x as u32) as usize] = c;
        }
    };
    for n in 0..3i32 {
        let cx = 32 + n * 64; // niche centre column
        let (nw, top, bot) = (24i32, 20i32, 236i32); // niche half-width, extents
        let arch_r = nw; // arch radius at the top
        let arch_cy = top + arch_r;
        for y in top..bot {
            for x in (cx - nw)..=(cx + nw) {
                // Inside the arched niche?
                let inside = if y < arch_cy {
                    let d = (((x - cx).pow(2) + (y - arch_cy).pow(2)) as f32).sqrt();
                    d <= arch_r as f32
                } else {
                    true
                };
                if !inside {
                    continue;
                }
                let edge = (x - cx).abs() >= nw - 2 || y >= bot - 2 || (y < arch_cy && {
                    let d = (((x - cx).pow(2) + (y - arch_cy).pow(2)) as f32).sqrt();
                    d >= arch_r as f32 - 2.0
                });
                put(&mut buf, x, y, if edge { frame } else { gold });
            }
        }
        // A standing figure: halo, head, robe.
        let fy = top + 40;
        for y in -14..14i32 {
            for x in -14..14i32 {
                if x * x + y * y <= 196 && x * x + y * y >= 121 {
                    put(&mut buf, cx + x, fy + y, halo);
                }
            }
        }
        for y in -10..10i32 {
            for x in -10..10i32 {
                if x * x + y * y <= 100 {
                    put(&mut buf, cx + x, fy + y, ochre);
                }
            }
        }
        for y in 0..150i32 {
            let hw = 16 - (y / 24);
            for x in -hw..hw {
                put(&mut buf, cx + x, fy + 16 + y, robe);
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

    // =============================================================== LANDMARK: ORTHODOX CHURCH
    church(&mut commands, &mut map, &mut meshes, &mut mats, &mut images, base);
}

/// The Orthodox church of Moșnița Veche (Biserica ortodoxă, 85 Strada Bistrei): a white-rendered
/// village church with a pitched nave, a semicircular apse, a tall bell tower over the painted
/// facade, a churchyard fence, a few cemetery crosses and a small red-roofed annex.
///
/// Built in a local frame: +X runs along the nave toward the APSE (NE), -X toward the TOWER and
/// FACADE (SW, facing the road), +Z across the width. A rotated parent sets it on the map.
fn church(
    commands: &mut Commands,
    map: &mut ResMut<crate::MapRes>,
    meshes: &mut ResMut<Assets<Mesh>>,
    mats: &mut ResMut<Assets<StandardMaterial>>,
    images: &mut ResMut<Assets<Image>>,
    base: f32,
) {
    let solid = |mats: &mut Assets<StandardMaterial>, r: u8, g: u8, b: u8, rough: f32| {
        mats.add(StandardMaterial { base_color: Color::srgb_u8(r, g, b), perceptual_roughness: rough, ..default() })
    };

    let center = Vec2::new(5374.1, 1805.1);
    let u = Vec2::new(0.93, -0.37).normalize(); // local +X on the map, toward the apse (NE)
    let perp = Vec2::new(u.y, -u.x); // local +Z on the map, across the width
    let yaw = (-u.y).atan2(u.x); // local +X -> u

    let (hl, hw, wall_h) = (9.35f32, 4.5f32, 8.0f32); // nave half-length, half-width, wall height

    // Collision ring from the four outer nave corners.
    let ring = vec![
        center + u * hl + perp * hw,
        center + u * hl - perp * hw,
        center - u * hl - perp * hw,
        center - u * hl + perp * hw,
    ];
    map.0.add_obstacle(ring, wall_h);
    // The tower gets its own small block at the SW (facade) end.
    let tc = center - u * hl;
    let tr = vec![
        tc + u * 2.5 + perp * 2.5,
        tc + u * 2.5 - perp * 2.5,
        tc - u * 2.5 - perp * 2.5,
        tc - u * 2.5 + perp * 2.5,
    ];
    map.0.add_obstacle(tr, 24.0);

    // Materials.
    let render = solid(mats, 238, 240, 238, 0.9); // white render #eef0ee
    let render2 = solid(mats, 228, 230, 226, 0.9); // a shade darker for cornices
    let roofm = solid(mats, 122, 138, 134, 0.75); // tin grey-green #7a8a86
    let tile = solid(mats, 158, 64, 42, 0.8); // red tile for the annex
    let wood = solid(mats, 92, 44, 34, 0.7); // dark red-brown door
    let stone = solid(mats, 196, 192, 182, 0.9); // fence pillars
    let iron = solid(mats, 34, 34, 38, 0.5); // gate bars, louvers, crosses
    let clockm = solid(mats, 244, 242, 236, 0.6); // clock face
    let gold = solid(mats, 210, 176, 90, 0.4); // crosses / cap trim

    let icon_tex = images.add(icons_image());
    let icon_mat = mats.add(StandardMaterial { base_color_texture: Some(icon_tex), perceptual_roughness: 0.7, ..default() });

    // --- Apse: a half-cylinder wall at the +X end, with a conical roof. ---
    let apse_r = hw;
    let apse_cx = hl; // apse circle centre on the nave end wall
    let seg = 14;
    let mut apse_tris: Vec<[Vec3; 3]> = Vec::new();
    for i in 0..seg {
        let a0 = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / seg as f32;
        let a1 = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * (i + 1) as f32 / seg as f32;
        let p0 = Vec3::new(apse_cx + apse_r * a0.cos(), 0.0, apse_r * a0.sin());
        let p1 = Vec3::new(apse_cx + apse_r * a1.cos(), 0.0, apse_r * a1.sin());
        let (t0, t1) = (p0 + Vec3::Y * wall_h, p1 + Vec3::Y * wall_h);
        apse_tris.push([p0, p1, t1]);
        apse_tris.push([p0, t1, t0]);
    }
    let apse_wall = tri_mesh(&apse_tris);
    // Conical half-dome roof over the apse.
    let apex = Vec3::new(apse_cx, wall_h + 3.2, 0.0);
    let mut cone_tris: Vec<[Vec3; 3]> = Vec::new();
    for i in 0..seg {
        let a0 = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * i as f32 / seg as f32;
        let a1 = -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * (i + 1) as f32 / seg as f32;
        let r = apse_r + 0.3;
        let p0 = Vec3::new(apse_cx + r * a0.cos(), wall_h, r * a0.sin());
        let p1 = Vec3::new(apse_cx + r * a1.cos(), wall_h, r * a1.sin());
        cone_tris.push([p0, p1, apex]);
    }
    let apse_roof = tri_mesh(&cone_tris);

    // --- Nave gable roof: ridge along X at z=0, eaves at z=±(hw+0.3). ---
    let (ex, ry) = (hw + 0.4, wall_h + 3.2);
    let rl = Vec3::new(-hl, ry, 0.0);
    let rr = Vec3::new(hl, ry, 0.0);
    let (fl, fr, bl, br) = (
        Vec3::new(-hl, wall_h, ex),
        Vec3::new(hl, wall_h, ex),
        Vec3::new(-hl, wall_h, -ex),
        Vec3::new(hl, wall_h, -ex),
    );
    let nave_roof = tri_mesh(&[
        [fl, fr, rr], [fl, rr, rl], // +Z slope
        [br, bl, rl], [br, rl, rr], // -Z slope
        [fl, rl, bl],               // -X gable fill
        [fr, br, rr],               // +X gable fill
    ]);

    commands
        .spawn((Transform { translation: Vec3::new(center.x, base, center.y), rotation: Quat::from_rotation_y(yaw), ..default() }, Visibility::default()))
        .with_children(|p| {
            // Nave body.
            p.spawn((Mesh3d(meshes.add(Cuboid::new(hl * 2.0, wall_h, hw * 2.0).mesh())), MeshMaterial3d(render.clone()), Transform::from_xyz(0.0, wall_h / 2.0, 0.0)));
            // Plinth.
            p.spawn((Mesh3d(meshes.add(Cuboid::new(hl * 2.0 + 0.2, 0.6, hw * 2.0 + 0.2).mesh())), MeshMaterial3d(render2.clone()), Transform::from_xyz(0.0, 0.3, 0.0)));
            // Roofs.
            p.spawn((Mesh3d(meshes.add(nave_roof)), MeshMaterial3d(roofm.clone()), Transform::IDENTITY));
            p.spawn((Mesh3d(meshes.add(apse_wall)), MeshMaterial3d(render.clone()), Transform::IDENTITY));
            p.spawn((Mesh3d(meshes.add(apse_roof)), MeshMaterial3d(roofm.clone()), Transform::IDENTITY));

            // Nave side windows: tall arched-feel panels along both long walls.
            let winm = mats.add(StandardMaterial { base_color: Color::srgb_u8(30, 40, 56), perceptual_roughness: 0.1, reflectance: 0.5, ..default() });
            for i in -2..=2 {
                let x = i as f32 * 3.2;
                for &zs in &[hw + 0.02, -hw - 0.02] {
                    p.spawn((Mesh3d(meshes.add(Cuboid::new(1.0, 2.8, 0.1).mesh())), MeshMaterial3d(render2.clone()), Transform::from_xyz(x, 3.6, zs)));
                    p.spawn((Mesh3d(meshes.add(Cuboid::new(0.7, 2.4, 0.14).mesh())), MeshMaterial3d(winm.clone()), Transform::from_xyz(x, 3.6, zs)));
                }
            }

            // Small stone cross above the apse.
            let apx = apse_cx + 0.5;
            p.spawn((Mesh3d(meshes.add(Cuboid::new(0.2, 1.4, 0.2).mesh())), MeshMaterial3d(stone.clone()), Transform::from_xyz(apx, wall_h + 3.8, 0.0)));
            p.spawn((Mesh3d(meshes.add(Cuboid::new(0.2, 0.2, 0.9).mesh())), MeshMaterial3d(stone.clone()), Transform::from_xyz(apx, wall_h + 4.0, 0.0)));

            // ---------------------------------------------------------------- BELL TOWER (−X end)
            let tx = -hl; // tower centred over the facade wall
            let stages = [(0.0f32, 8.0f32, 5.0f32), (8.0, 16.0, 4.6), (16.0, 21.0, 4.2)];
            for &(y0, y1, s) in &stages {
                p.spawn((Mesh3d(meshes.add(Cuboid::new(s, y1 - y0, s).mesh())), MeshMaterial3d(render.clone()), Transform::from_xyz(tx, (y0 + y1) / 2.0, 0.0)));
                // String-course cornice at each stage top.
                p.spawn((Mesh3d(meshes.add(Cuboid::new(s + 0.4, 0.4, s + 0.4).mesh())), MeshMaterial3d(render2.clone()), Transform::from_xyz(tx, y1, 0.0)));
            }
            // Dark louvered belfry openings on all four faces of the top stage.
            for &(dx, dz) in &[(-2.12f32, 0.0f32), (2.12, 0.0), (0.0, -2.12), (0.0, 2.12)] {
                let (sx, sz) = if dx.abs() > dz.abs() { (0.2, 2.2) } else { (2.2, 0.2) };
                p.spawn((Mesh3d(meshes.add(Cuboid::new(sx, 3.0, sz).mesh())), MeshMaterial3d(iron.clone()), Transform::from_xyz(tx + dx, 18.3, dz)));
            }
            // Round clock face near the top, on the facade (−X) side.
            p.spawn((Mesh3d(meshes.add(Cylinder::new(0.9, 0.2).mesh())), MeshMaterial3d(clockm.clone()), Transform { translation: Vec3::new(tx - 2.12, 20.3, 0.0), rotation: Quat::from_rotation_z(std::f32::consts::FRAC_PI_2), ..default() }));
            // Spire: a slender pyramid cap, with a cross on top.
            let spire = {
                let s = 2.1f32;
                let apx2 = Vec3::new(tx, 26.5, 0.0);
                let c = [
                    Vec3::new(tx - s, 21.0, -s), Vec3::new(tx + s, 21.0, -s),
                    Vec3::new(tx + s, 21.0, s), Vec3::new(tx - s, 21.0, s),
                ];
                tri_mesh(&[
                    [c[0], c[1], apx2], [c[1], c[2], apx2],
                    [c[2], c[3], apx2], [c[3], c[0], apx2],
                ])
            };
            p.spawn((Mesh3d(meshes.add(spire)), MeshMaterial3d(roofm.clone())));
            p.spawn((Mesh3d(meshes.add(Cuboid::new(0.18, 1.6, 0.18).mesh())), MeshMaterial3d(gold.clone()), Transform::from_xyz(tx, 27.4, 0.0)));
            p.spawn((Mesh3d(meshes.add(Cuboid::new(0.18, 0.18, 0.9).mesh())), MeshMaterial3d(gold.clone()), Transform::from_xyz(tx, 27.6, 0.0)));

            // ---------------------------------------------------------------- FACADE (−X face)
            let fx = -hl - 2.52; // just outside the facade wall / tower base
            // Curved baroque pediment: a stepped gable above the entrance.
            p.spawn((Mesh3d(meshes.add(Cuboid::new(0.3, 1.6, 4.2).mesh())), MeshMaterial3d(render2.clone()), Transform::from_xyz(fx, 8.8, 0.0)));
            p.spawn((Mesh3d(meshes.add(Cuboid::new(0.3, 1.2, 2.6).mesh())), MeshMaterial3d(render2.clone()), Transform::from_xyz(fx, 9.8, 0.0)));
            // Three painted icon niches (generated texture) across the facade.
            p.spawn((Mesh3d(meshes.add(Cuboid::new(0.2, 3.2, 4.2).mesh())), MeshMaterial3d(icon_mat.clone()), Transform::from_xyz(fx, 5.6, 0.0), NotShadowCaster));
            // Tall arched wooden double door at the centre base.
            p.spawn((Mesh3d(meshes.add(Cuboid::new(0.2, 3.4, 1.9).mesh())), MeshMaterial3d(render2.clone()), Transform::from_xyz(fx + 0.01, 1.9, 0.0)));
            p.spawn((Mesh3d(meshes.add(Cuboid::new(0.24, 3.0, 1.5).mesh())), MeshMaterial3d(wood.clone()), Transform::from_xyz(fx - 0.04, 1.7, 0.0)));
            p.spawn((Mesh3d(meshes.add(Cuboid::new(0.26, 3.0, 0.08).mesh())), MeshMaterial3d(iron.clone()), Transform::from_xyz(fx - 0.06, 1.7, 0.0)));

            // ---------------------------------------------------------------- ANNEX (red hip roof)
            // A small building to the left of the facade (toward −Z of the facade).
            {
                let (ax, az) = (-hl - 4.0, -8.5);
                p.spawn((Mesh3d(meshes.add(Cuboid::new(4.0, 2.8, 3.4).mesh())), MeshMaterial3d(render.clone()), Transform::from_xyz(ax, 1.4, az)));
                let (ex2, ez2, ay, rx2) = (2.2f32, 1.9f32, 2.8 + 1.2, 0.8f32);
                let eave = |sx: f32, sz: f32| Vec3::new(ax + sx * ex2, 2.8, az + sz * ez2);
                let (rl2, rr2) = (Vec3::new(ax - rx2, ay, az), Vec3::new(ax + rx2, ay, az));
                let (ff, fb, bf, bb) = (eave(1.0, 1.0), eave(-1.0, 1.0), eave(1.0, -1.0), eave(-1.0, -1.0));
                let hip = tri_mesh(&[
                    [fb, ff, rr2], [fb, rr2, rl2],
                    [bf, bb, rl2], [bf, rl2, rr2],
                    [bb, fb, rl2], [ff, bf, rr2],
                ]);
                p.spawn((Mesh3d(meshes.add(hip)), MeshMaterial3d(tile.clone())));
            }

            // ---------------------------------------------------------------- CEMETERY crosses (+Z side)
            for i in 0..4 {
                let (cx, cz) = (-4.0 + i as f32 * 2.4, hw + 6.0);
                p.spawn((Mesh3d(meshes.add(Cuboid::new(0.15, 1.3, 0.15).mesh())), MeshMaterial3d(stone.clone()), Transform::from_xyz(cx, 0.65, cz)));
                p.spawn((Mesh3d(meshes.add(Cuboid::new(0.15, 0.15, 0.7).mesh())), MeshMaterial3d(stone.clone()), Transform::from_xyz(cx, 1.05, cz)));
            }

            // ---------------------------------------------------------------- CHURCHYARD FENCE
            let (fhl, fhw) = (hl + 7.0, hw + 9.0); // yard half-extents
            // Perimeter pillars with low wall segments between them.
            let nx = 7;
            let nz = 5;
            for i in 0..=nx {
                let x = -fhl + 2.0 * fhl * i as f32 / nx as f32;
                for &z in &[-fhw, fhw] {
                    p.spawn((Mesh3d(meshes.add(Cuboid::new(0.5, 1.6, 0.5).mesh())), MeshMaterial3d(stone.clone()), Transform::from_xyz(x, 0.8, z)));
                    if i < nx {
                        let xw = x + fhl / nx as f32;
                        p.spawn((Mesh3d(meshes.add(Cuboid::new(2.0 * fhl / nx as f32 - 0.5, 0.8, 0.25).mesh())), MeshMaterial3d(render.clone()), Transform::from_xyz(xw, 0.4, z)));
                    }
                }
            }
            for j in 0..=nz {
                let z = -fhw + 2.0 * fhw * j as f32 / nz as f32;
                for &x in &[-fhl, fhl] {
                    p.spawn((Mesh3d(meshes.add(Cuboid::new(0.5, 1.6, 0.5).mesh())), MeshMaterial3d(stone.clone()), Transform::from_xyz(x, 0.8, z)));
                    // Leave the front (−X) wall open where the gate is; wall the rest.
                    if j < nz && !(x < 0.0 && (z + fhw / nz as f32).abs() < fhw * 0.5) {
                        let zw = z + fhw / nz as f32;
                        p.spawn((Mesh3d(meshes.add(Cuboid::new(0.25, 0.8, 2.0 * fhw / nz as f32 - 0.5).mesh())), MeshMaterial3d(render.clone()), Transform::from_xyz(x, 0.4, zw)));
                    }
                }
            }
            // Wrought-iron gate: thin dark vertical bars at the front (−X), centred.
            for i in -5..=5 {
                p.spawn((Mesh3d(meshes.add(Cuboid::new(0.08, 1.5, 0.08).mesh())), MeshMaterial3d(iron.clone()), Transform::from_xyz(-fhl, 0.75, i as f32 * 0.45)));
            }
            p.spawn((Mesh3d(meshes.add(Cuboid::new(0.1, 0.1, 5.0).mesh())), MeshMaterial3d(iron.clone()), Transform::from_xyz(-fhl, 1.5, 0.0)));
        });
}
