//! The map: roads, buildings, water and land read from assets/map.bin (made by
//! tools/osm2map.py from OpenStreetMap), plus grids for fast "what is here" questions.
//! Coordinates are metres: x east, z south.

use bevy::math::Vec2;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RoadKind {
    Motorway,
    Primary,
    Secondary,
    Tertiary,
    Residential,
    Service,
    Track,
    Path,
    Rail,
    Tram,
}

impl RoadKind {
    fn from(v: u8) -> RoadKind {
        use RoadKind::*;
        [Motorway, Primary, Secondary, Tertiary, Residential, Service, Track, Path, Rail, Tram][v.min(9) as usize]
    }
    /// Can a car drive on it?
    pub fn drivable(self) -> bool {
        !matches!(self, RoadKind::Path | RoadKind::Rail | RoadKind::Tram)
    }
}

#[derive(Clone)]
pub struct Road {
    pub kind: RoadKind,
    pub width: f32,
    pub dirt: bool,
    pub bridge: bool,
    pub oneway: bool,
    pub name: String,
    pub pts: Vec<Vec2>,
    /// A village street (see `Map::is_village`): all of them, on this map.
    pub village: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildingKind {
    House,
    Apartments,
    Industrial,
    Church,
    Commercial,
    Other,
    /// A garage, shed or summer kitchen in a yard.
    Shed,
}

/// Boxes kept clear of generated houses: the Lidl parking lot up to Drumul Boilor.
/// Removing these also drops the plain OSM shop box so the detailed model stands alone.
const CLEAR_ZONES: [(Vec2, Vec2); 2] = [
    (Vec2::new(3736.0, 1818.0), Vec2::new(3840.0, 1936.0)),
    (Vec2::new(5295.0, 1808.0), Vec2::new(5345.0, 1858.0)), // Carrefour Express lot
];

#[derive(Clone)]
pub struct Building {
    /// Stable seed for the building's procedural look, from its outline (not its index, which
    /// shifts whenever the map is cropped differently): world.rs and props.rs must agree on it.
    pub id: u64,
    pub height: f32,
    pub kind: BuildingKind,
    pub ring: Vec<Vec2>,
    pub min: Vec2,
    pub max: Vec2,
    /// A tree trunk or pole added by props (see add_plant_obstacle).
    pub plant: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LandKind {
    Grass,
    Forest,
    Farmland,
    Residential,
    Industrial,
    Parking,
    Meadow,
    Cemetery,
    Pitch,
    Orchard,
}

impl LandKind {
    fn from(v: u8) -> LandKind {
        use LandKind::*;
        [Grass, Forest, Farmland, Residential, Industrial, Parking, Meadow, Cemetery, Pitch, Orchard][v.min(9) as usize]
    }
}

#[derive(Clone)]
pub struct Land {
    pub kind: LandKind,
    pub ring: Vec<Vec2>,
}

#[derive(Clone)]
pub struct Place {
    pub name: String,
    pub kind: String,
    pub pos: Vec2,
}

/// A speed hump from OpenStreetMap's traffic_calming nodes, laid across its road.
#[derive(Clone)]
pub struct Bump {
    pub pos: Vec2,
    /// Unit vector along the road.
    pub dir: Vec2,
    /// Width of the road there.
    pub width: f32,
    /// A raised table with a zebra crossing on it, as opposed to a plain narrow hump.
    pub table: bool,
}

pub struct Map {
    pub roads: Vec<Road>,
    pub buildings: Vec<Building>,
    pub water: Vec<Vec<Vec2>>,
    pub rivers: Vec<(f32, Vec<Vec2>)>,
    pub land: Vec<Land>,
    pub trees: Vec<Vec2>,
    pub signals: Vec<Vec2>,
    pub places: Vec<Place>,
    pub bumps: Vec<Bump>,
    pub min: Vec2,
    pub max: Vec2,
    building_grid: Grid,
    road_grid: Grid,
    water_grid: Grid,
}

const CELL: f32 = 48.0;

/// The widest a village street of this kind gets, in metres.
fn village_width(kind: RoadKind) -> f32 {
    match kind {
        RoadKind::Primary => 7.5,
        RoadKind::Secondary => 6.4,
        RoadKind::Tertiary => 6.0,
        RoadKind::Residential => 5.6,
        _ => f32::MAX,
    }
}

/// Lists of item ids per square cell.
#[derive(Default)]
struct Grid {
    cells: HashMap<(i32, i32), Vec<u32>>,
}

impl Grid {
    fn key(p: Vec2) -> (i32, i32) {
        ((p.x / CELL).floor() as i32, (p.y / CELL).floor() as i32)
    }
    fn insert_box(&mut self, id: u32, min: Vec2, max: Vec2) {
        let (a, b) = (Self::key(min), Self::key(max));
        for y in a.1..=b.1 {
            for x in a.0..=b.0 {
                self.cells.entry((x, y)).or_default().push(id);
            }
        }
    }
    fn near(&self, p: Vec2) -> &[u32] {
        self.cells.get(&Self::key(p)).map(|v| v.as_slice()).unwrap_or(&[])
    }
}

/// Grid padding for buildings and obstacles: more than the car's 0.88 m collision circle.
const OBSTACLE_PAD: f32 = 1.0;

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn u8(&mut self) -> u8 {
        let v = self.b[self.i];
        self.i += 1;
        v
    }
    fn u32(&mut self) -> u32 {
        let v = u32::from_le_bytes(self.b[self.i..self.i + 4].try_into().unwrap());
        self.i += 4;
        v
    }
    fn f32(&mut self) -> f32 {
        f32::from_bits(self.u32())
    }
    fn s(&mut self) -> String {
        let n = self.u8() as usize;
        let s = String::from_utf8_lossy(&self.b[self.i..self.i + n]).into_owned();
        self.i += n;
        s
    }
    fn pts(&mut self) -> Vec<Vec2> {
        let n = self.u32() as usize;
        (0..n).map(|_| Vec2::new(self.f32(), self.f32())).collect()
    }
}

fn bounds(pts: &[Vec2]) -> (Vec2, Vec2) {
    let mut min = Vec2::splat(f32::MAX);
    let mut max = Vec2::splat(f32::MIN);
    for p in pts {
        min = min.min(*p);
        max = max.max(*p);
    }
    (min, max)
}

impl Map {
    pub fn load(bytes: &[u8]) -> Map {
        assert!(bytes.starts_with(b"GTIMAP2\0"), "not a map file (or an old one: run tools/osm2map.py)");
        let mut r = Reader { b: bytes, i: 8 };
        let mut roads = (0..r.u32())
            .map(|_| {
                let kind = RoadKind::from(r.u8());
                let width = r.f32();
                let dirt = r.u8() != 0;
                let bridge = r.u8() != 0;
                let oneway = r.u8() != 0;
                let name = r.s();
                let pts = r.pts();
                Road { kind, width, dirt, bridge, oneway, name, pts, village: true }
            })
            .collect::<Vec<_>>();
        let buildings = (0..r.u32())
            .map(|_| {
                let height = r.f32();
                let kind = match r.u8() {
                    0 => BuildingKind::House,
                    1 => BuildingKind::Apartments,
                    2 => BuildingKind::Industrial,
                    3 => BuildingKind::Church,
                    4 => BuildingKind::Commercial,
                    6 => BuildingKind::Shed,
                    _ => BuildingKind::Other,
                };
                let mut ring = r.pts();
                if ring.len() > 1 && ring[0].distance(*ring.last().unwrap()) < 0.05 {
                    ring.pop();
                }
                let (min, max) = bounds(&ring);
                let q = |v: f32| (v * 10.0).round() as i64 as u64;
                let id = (q(min.x) ^ q(min.y).rotate_left(21) ^ q(max.x).rotate_left(42) ^ q(max.y).rotate_left(11)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                Building { id, height, kind, ring, min, max, plant: false }
            })
            .filter(|b| b.ring.len() >= 3)
            .collect::<Vec<_>>();
        let water = (0..r.u32()).map(|_| r.pts()).collect::<Vec<_>>();
        let rivers = (0..r.u32()).map(|_| (r.f32(), r.pts())).collect::<Vec<_>>();
        let land = (0..r.u32()).map(|_| Land { kind: LandKind::from(r.u8()), ring: r.pts() }).collect::<Vec<_>>();
        let trees = (0..r.u32()).map(|_| Vec2::new(r.f32(), r.f32())).collect();
        let signals = (0..r.u32()).map(|_| Vec2::new(r.f32(), r.f32())).collect();
        let places = (0..r.u32())
            .map(|_| {
                let name = r.s();
                let kind = r.s();
                Place { name, kind, pos: Vec2::new(r.f32(), r.f32()) }
            })
            .collect::<Vec<Place>>();
        let calming = (0..r.u32()).map(|_| (r.u8() == 0, Vec2::new(r.f32(), r.f32()))).collect::<Vec<_>>();

        for road in &mut roads {
            // One-way carriageways and city streets keep their mapped width.
            if !road.oneway && road.pts.iter().any(|p| in_village(*p)) {
                road.width = road.width.min(village_width(road.kind));
            }
        }

        // Keep the shops' forecourts clear of generated houses baked into the map.
        let mut buildings = buildings;
        buildings.retain(|b| {
            let c = (b.min + b.max) * 0.5;
            // Demolished: the single-storey bungalow across the back garden.
            if c.distance(Vec2::new(0.0, 0.0)) < 3.0 {
                return false;
            }
            !CLEAR_ZONES.iter().any(|&(lo, hi)| c.cmpge(lo).all() && c.cmple(hi).all())
        });
        let mut map = Map::assemble(roads, buildings, water, rivers, land, trees, signals, places);
        map.bumps = calming.into_iter().filter_map(|(table, p)| map.bump_at(p, table)).collect();
        map
    }

    /// A map of only what `keep` says yes to (buildings by their middle, roads, water and land
    /// if any point is kept), with its own grids. Props are built on the villages' crop.
    pub fn crop(&self, keep: impl Fn(Vec2) -> bool) -> Map {
        let any = |pts: &[Vec2]| pts.iter().any(|p| keep(*p));
        // Phones: roads are cut at the edge (one point past it, so they run on out of sight)
        // instead of kept whole: a long road touching the zone made the world (and the ground
        // and verges built along it) reach kilometres out.
        let roads = if crate::touch::lite() {
            self.roads.iter().flat_map(|r| clip_road(r, &keep)).collect()
        } else {
            self.roads.iter().filter(|r| any(&r.pts)).cloned().collect()
        };
        let buildings = self.buildings.iter().filter(|b| keep((b.min + b.max) * 0.5)).cloned().collect();
        let water = self.water.iter().filter(|w| any(w)).cloned().collect();
        let rivers = self.rivers.iter().filter(|(_, w)| any(w)).cloned().collect();
        let land = self.land.iter().filter(|l| any(&l.ring)).cloned().collect();
        let trees = self.trees.iter().copied().filter(|p| keep(*p)).collect();
        let signals = self.signals.iter().copied().filter(|p| keep(*p)).collect();
        let mut map = Map::assemble(roads, buildings, water, rivers, land, trees, signals, self.places.clone());
        map.bumps = self.bumps.iter().filter(|b| keep(b.pos)).cloned().collect();
        map
    }

    /// Phone tier 0: the roads (and their bumps) only, no buildings, water, land or trees.
    pub fn roads_only(self) -> Map {
        let mut map = Map::assemble(self.roads, Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), self.places);
        map.bumps = self.bumps;
        map
    }

    #[allow(clippy::too_many_arguments)]
    fn assemble(roads: Vec<Road>, buildings: Vec<Building>, water: Vec<Vec<Vec2>>, rivers: Vec<(f32, Vec<Vec2>)>, land: Vec<Land>, trees: Vec<Vec2>, signals: Vec<Vec2>, places: Vec<Place>) -> Map {
        let mut building_grid = Grid::default();
        for (i, b) in buildings.iter().enumerate() {
            // Padded so a car circle centred in the next cell still finds an obstacle it touches.
            building_grid.insert_box(i as u32, b.min - Vec2::splat(OBSTACLE_PAD), b.max + Vec2::splat(OBSTACLE_PAD));
        }
        let mut road_grid = Grid::default();
        let mut min = Vec2::splat(f32::MAX);
        let mut max = Vec2::splat(f32::MIN);
        for (i, road) in roads.iter().enumerate() {
            let (a, b) = bounds(&road.pts);
            min = min.min(a);
            max = max.max(b);
            // Per segment, so long roads don't fill huge boxes.
            for w in road.pts.windows(2) {
                let pad = Vec2::splat(road.width / 2.0 + 1.0);
                road_grid.insert_box(i as u32, w[0].min(w[1]) - pad, w[0].max(w[1]) + pad);
            }
        }
        let mut water_grid = Grid::default();
        for (i, ring) in water.iter().enumerate() {
            let (a, b) = bounds(ring);
            water_grid.insert_box(i as u32, a, b);
        }
        for (i, (w, pts)) in rivers.iter().enumerate() {
            for s in pts.windows(2) {
                let pad = Vec2::splat(w / 2.0);
                water_grid.insert_box((i + water.len()) as u32, s[0].min(s[1]) - pad, s[0].max(s[1]) + pad);
            }
        }
        Map { roads, buildings, water, rivers, land, trees, signals, places, bumps: Vec::new(), min, max, building_grid, road_grid, water_grid }
    }

    /// Is `p` in a village rather than in the city?
    pub fn is_village(&self, p: Vec2) -> bool {
        in_village(p)
    }

    /// Lays a speed hump across the paved road that passes through `p`.
    fn bump_at(&self, p: Vec2, table: bool) -> Option<Bump> {
        let mut best: Option<(f32, Bump)> = None;
        for &i in self.road_grid.near(p) {
            let r = &self.roads[i as usize];
            if !r.kind.drivable() || r.dirt || r.kind == RoadKind::Track {
                continue;
            }
            for s in r.pts.windows(2) {
                let c = closest_on_segment(p, s[0], s[1]);
                let d = c.distance(p);
                let dir = (s[1] - s[0]).normalize_or_zero();
                if d < 3.0 && dir != Vec2::ZERO && best.as_ref().is_none_or(|b| d < b.0) {
                    best = Some((d, Bump { pos: c, dir, width: r.width, table }));
                }
            }
        }
        best.map(|b| b.1)
    }

    /// Buildings whose boxes (padded by OBSTACLE_PAD) touch the cell of `p`.
    /// Adds something solid that is not a mapped building (a fence, a parked car) so the car
    /// collides with it and the camera keeps out of it. Call after world::build has drawn the
    /// mapped buildings, or the obstacle would be drawn as a house.
    pub fn add_obstacle(&mut self, ring: Vec<Vec2>, height: f32) {
        let (min, max) = bounds(&ring);
        let id = self.buildings.len() as u32;
        self.building_grid.insert_box(id, min - Vec2::splat(OBSTACLE_PAD), max + Vec2::splat(OBSTACLE_PAD));
        self.buildings.push(Building { id: 0, height, kind: BuildingKind::Other, ring, min, max, plant: false });
    }

    /// A tree trunk or a pole: solid only while the "solid trees and poles" setting is on, and
    /// never in the camera's way.
    pub fn add_plant_obstacle(&mut self, ring: Vec<Vec2>, height: f32) {
        self.add_obstacle(ring, height);
        if let Some(b) = self.buildings.last_mut() {
            b.plant = true;
        }
    }

    pub fn buildings_near(&self, p: Vec2) -> impl Iterator<Item = &Building> {
        self.building_grid.near(p).iter().map(|&i| &self.buildings[i as usize])
    }

    /// The road under `p`, if any: the widest drivable one.
    pub fn road_at(&self, p: Vec2) -> Option<&Road> {
        let mut best: Option<&Road> = None;
        for &i in self.road_grid.near(p) {
            let r = &self.roads[i as usize];
            if !r.kind.drivable() {
                continue;
            }
            if dist_to_line(p, &r.pts) <= r.width / 2.0 + 0.5 && best.is_none_or(|b| b.width < r.width) {
                best = Some(r);
            }
        }
        best
    }

    /// The nearest drivable road point within `radius`, with the road's direction there.
    pub fn nearest_road(&self, p: Vec2, radius: f32) -> Option<(Vec2, Vec2, &Road)> {
        let mut best: Option<(f32, Vec2, Vec2, &Road)> = None;
        let steps = (radius / CELL).ceil() as i32;
        for dy in -steps..=steps {
            for dx in -steps..=steps {
                let q = p + Vec2::new(dx as f32, dy as f32) * CELL;
                for &i in self.road_grid.near(q) {
                    let r = &self.roads[i as usize];
                    if !r.kind.drivable() || matches!(r.kind, RoadKind::Track) {
                        continue;
                    }
                    for s in r.pts.windows(2) {
                        let c = closest_on_segment(p, s[0], s[1]);
                        let d = c.distance(p);
                        if d < radius && best.is_none_or(|b| d < b.0) {
                            best = Some((d, c, (s[1] - s[0]).normalize_or_zero(), r));
                        }
                    }
                }
            }
        }
        best.map(|b| (b.1, b.2, b.3))
    }

    /// Is `p` in water that isn't spanned by a bridge?
    pub fn in_water(&self, p: Vec2) -> bool {
        let wet = self.water_grid.near(p).iter().any(|&i| {
            let i = i as usize;
            if i < self.water.len() {
                point_in_polygon(p, &self.water[i])
            } else {
                let (w, pts) = &self.rivers[i - self.water.len()];
                *w >= 8.0 && dist_to_line(p, pts) < w / 2.0
            }
        });
        if !wet {
            return false;
        }
        // On a bridge (or any road crossing the water) is dry.
        self.road_at(p).is_none()
    }
}

pub fn closest_on_segment(p: Vec2, a: Vec2, b: Vec2) -> Vec2 {
    let ab = b - a;
    let l2 = ab.length_squared();
    if l2 < 1e-6 {
        return a;
    }
    let t = ((p - a).dot(ab) / l2).clamp(0.0, 1.0);
    a + ab * t
}

pub fn dist_to_line(p: Vec2, pts: &[Vec2]) -> f32 {
    pts.windows(2).map(|s| closest_on_segment(p, s[0], s[1]).distance(p)).fold(f32::MAX, f32::min)
}

pub fn point_in_polygon(p: Vec2, ring: &[Vec2]) -> bool {
    let mut inside = false;
    let n = ring.len();
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (ring[i], ring[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Pushes a circle out of a polygon. Returns the push and the surface normal, if they touch.
pub fn push_circle_out(c: Vec2, r: f32, ring: &[Vec2]) -> Option<(Vec2, Vec2)> {
    let inside = point_in_polygon(c, ring);
    let mut best = (f32::MAX, Vec2::ZERO);
    let n = ring.len();
    for i in 0..n {
        let q = closest_on_segment(c, ring[i], ring[(i + 1) % n]);
        let d = q.distance(c);
        if d < best.0 {
            best = (d, q);
        }
    }
    let (d, q) = best;
    if inside {
        let normal = (q - c).normalize_or_zero();
        Some((normal * (d + r), normal))
    } else if d < r {
        let normal = (c - q).normalize_or_zero();
        Some((normal * (r - d), normal))
    } else {
        None
    }
}

/// Built in full procedural detail (houses with windows and porches, yards, fences, poles,
/// signs, parked cars): Moșnița Veche and the north of Moșnița Nouă, the game's home. South,
/// west, north, east in degrees. Everywhere else (Timișoara, the other villages) gets plain
/// roofed buildings and no props, so the 23 x 12 km map fits in the browser's memory: built
/// all at once, full detail everywhere would need ~50M vertices, ~4 GB of wasm heap.
const DETAIL_ZONES: [(f64, f64, f64, f64); 1] = [(45.715, 21.290, 45.760, 21.370)];

/// The villages and their farmland: crop strips, hedges, river banks, woods and roadside
/// verges are planted here (with a 300 m margin); elsewhere the meadow under the map shows.
const VILLAGES: [(f64, f64, f64, f64); 4] = [
    (45.715, 21.290, 45.760, 21.370), // Moșnița Veche
    (45.700, 21.300, 45.725, 21.350), // Moșnița Nouă
    (45.743, 21.366, 45.766, 21.398), // Bucovăț
    (45.741, 21.404, 45.760, 21.435), // Bazoșu Nou
];

fn in_box(p: Vec2, zones: &[(f64, f64, f64, f64)], margin: f32) -> bool {
    zones.iter().any(|&(s, w, n, e)| {
        let (a, b) = (crate::proj(n, w) - margin, crate::proj(s, e) + margin);
        p.x >= a.x && p.x <= b.x && p.y >= a.y && p.y <= b.y
    })
}

/// Is `p` (map metres) where the world is built in full detail? Phone tiers 0 and 1 only near
/// the start spot (`NEAR`); the rest of the village gets the city's plain roofed buildings and no
/// yards or props.
pub fn in_detail_zone(p: Vec2) -> bool {
    in_box(p, &DETAIL_ZONES, 0.0) && (crate::touch::tier() >= 2 || p.distance(near_middle()) < NEAR)
}

/// Phone tiers 0 and 1: houses, yards and props are drawn in full this close to the middle
/// between the two start spots, m: the Lidl on Drumul Boilor (the default start) and the home
/// plot (key 0), ~800 m apart, so each has 300 m or more of detail round it.
const NEAR: f32 = 700.0;

fn near_middle() -> Vec2 {
    static AT: std::sync::OnceLock<Vec2> = std::sync::OnceLock::new();
    *AT.get_or_init(|| {
        let home = crate::home::start().0;
        let lidl = crate::LANDMARKS.iter().find(|l| l.0.starts_with("Lidl")).map_or(home, |l| crate::proj(l.1, l.2));
        (home + lidl) / 2.0
    })
}

/// The built-up parts of Moșnița Veche (with Tineret) and Moșnița Nouă (with Europa and Serena),
/// south, west, north, east. Tighter than `VILLAGES`, whose Moșnița Veche box (made for the
/// countryside) also takes in Ghiroda, Plopi, Bucovăț, Albina and the edge of Timișoara: with
/// those the phone world had ~9200 detailed houses and needed 2.6 GB of wasm heap.
const LITE: [(f64, f64, f64, f64); 2] = [
    (45.7283, 21.311, 45.7495, 21.345), // Moșnița Veche
    (45.7010, 21.281, 45.7345, 21.336), // Moșnița Nouă
];

/// The kept stretches of `r`: each run of points `keep` says yes to, plus one point either side.
fn clip_road(r: &Road, keep: &impl Fn(Vec2) -> bool) -> Vec<Road> {
    let n = r.pts.len();
    let inside: Vec<bool> = r.pts.iter().map(|p| keep(*p)).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        if !inside[i] {
            i += 1;
            continue;
        }
        let mut j = i;
        while j + 1 < n && inside[j + 1] {
            j += 1;
        }
        let (a, b) = (i.saturating_sub(1), (j + 1).min(n - 1));
        if b > a {
            out.push(Road { pts: r.pts[a..=b].to_vec(), ..r.clone() });
        }
        i = j + 1;
    }
    out
}

/// The phone world's villages and the fields kept round them, by `touch::tier`: tier 2 has
/// Moșnița Veche and Moșnița Nouă with 800 m of fields; tiers 0 and 1 Moșnița Veche alone with
/// `LITE_MARGIN`.
fn lite_zones() -> (&'static [(f64, f64, f64, f64)], f32) {
    if crate::touch::tier() >= 2 { (&LITE, 800.0) } else { (&LITE[..1], LITE_MARGIN) }
}

/// Tiers 0 and 1: fields kept round Moșnița Veche, m. Past them the plain meadow and the fog.
const LITE_MARGIN: f32 = 400.0;

/// The phone world (touch::lite), see `lite_zones`.
pub fn in_lite_zone(p: Vec2) -> bool {
    let (zones, margin) = lite_zones();
    in_box(p, zones, margin)
}

/// The phone world's corners (north-west, south-east, map metres), for the big map.
pub fn lite_bounds() -> (Vec2, Vec2) {
    let (zones, margin) = lite_zones();
    let (mut a, mut b) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
    for &(s, w, n, e) in zones {
        a = a.min(crate::proj(n, w));
        b = b.max(crate::proj(s, e));
    }
    (a - margin, b + margin)
}

/// Is `p` in one of the villages or the farmland round it?
pub fn in_country_zone(p: Vec2) -> bool {
    in_box(p, &VILLAGES, 300.0)
}

/// Is `p` in one of the villages proper (no margin)?
pub fn in_village(p: Vec2) -> bool {
    in_box(p, &VILLAGES, 0.0)
}

