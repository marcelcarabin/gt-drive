"""Turns the OpenStreetMap downloads in data/osm/ into assets/map.bin, the game's map.

The map is cropped to Mosnita Veche and its surroundings (BBOX), all of it countryside.

Coordinates become metres on a flat plane: x east, z south (Bevy's -z is north), centred
between Timisoara and Mosnita Veche. Map data (c) OpenStreetMap contributors, ODbL.

Run: python3 tools/osm2map.py
"""
import json, math, os, struct, sys

ROOT = os.path.join(os.path.dirname(__file__), "..")
OSM = os.path.join(ROOT, "data", "osm")
OUT = os.path.join(ROOT, "assets", "map.bin")

LAT0, LON0 = 45.75, 21.265
KX = math.cos(math.radians(LAT0)) * 111320.0
KZ = 110540.0
# South, west, north, east: Timisoara, Mosnita Veche and Mosnita Noua, Bucovat and Bazosu Nou.
BBOX = (45.700, 21.140, 45.805, 21.440)
try:
    # Optional, untracked: a hand-built plot (map metres) to keep clear of generated buildings.
    from home_local import HOME
except ImportError:
    HOME = None


def proj(lat, lon):
    return ((lon - LON0) * KX, -(lat - LAT0) * KZ)


X0, Z1 = proj(BBOX[0], BBOX[1])
X1, Z0 = proj(BBOX[2], BBOX[3])


def inside(p):
    return X0 <= p[0] <= X1 and Z0 <= p[1] <= Z1


def clip_line(pts):
    """The pieces of a polyline that lie inside the crop box."""
    pieces, cur = [], []
    for a, b in zip(pts, pts[1:]):
        t0, t1 = 0.0, 1.0
        dx, dz = b[0] - a[0], b[1] - a[1]
        for d, q in ((-dx, a[0] - X0), (dx, X1 - a[0]), (-dz, a[1] - Z0), (dz, Z1 - a[1])):
            if d == 0:
                if q < 0:
                    t0 = 2.0
            elif d < 0:
                t0 = max(t0, q / d)
            else:
                t1 = min(t1, q / d)
        if t0 > t1:
            continue
        s = (a[0] + dx * t0, a[1] + dz * t0) if t0 > 0 else a
        e = (a[0] + dx * t1, a[1] + dz * t1) if t1 < 1 else b
        if cur and not close(cur[-1], s):
            pieces.append(cur)
            cur = []
        if not cur:
            cur = [s]
        cur.append(e)
    if cur:
        pieces.append(cur)
    return pieces


def clip_ring(ring):
    """A polygon cut down to the crop box (Sutherland-Hodgman). Empty if nothing is left."""
    for axis, limit, keep_above in ((0, X0, True), (0, X1, False), (1, Z0, True), (1, Z1, False)):
        out = []
        for i, b in enumerate(ring):
            a = ring[i - 1]
            ia = a[axis] >= limit if keep_above else a[axis] <= limit
            ib = b[axis] >= limit if keep_above else b[axis] <= limit
            if ia != ib:
                t = (limit - a[axis]) / (b[axis] - a[axis])
                out.append((a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t))
            if ib:
                out.append(b)
        ring = out
        if not ring:
            break
    return ring if len(ring) >= 3 else []


def in_ring(p, ring):
    inside_it, j = False, len(ring) - 1
    for i in range(len(ring)):
        a, b = ring[i], ring[j]
        if (a[1] > p[1]) != (b[1] > p[1]) and p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]:
            inside_it = not inside_it
        j = i
    return inside_it


_CACHE = None


def load(name):
    """Features of one kind from data/tm.geojsonseq (osmium export of the area), shaped like
    Overpass elements: ways with a "geometry" list of lat/lon, nodes with lat/lon."""
    global _CACHE
    if _CACHE is None:
        _CACHE = {"roads": [], "water": [], "land": [], "buildings": [], "pois": []}
        for line in open(os.path.join(ROOT, "data", "tm.geojsonseq")):
            line = line.strip().lstrip("\x1e")
            if not line:
                continue
            f = json.loads(line)
            tags = {k: v for k, v in f["properties"].items() if not k.startswith("@")}
            g = f["geometry"]
            ll = lambda c: {"lat": c[1], "lon": c[0]}
            if g["type"] == "Point":
                els = [{"type": "node", "tags": tags, "lat": g["coordinates"][1], "lon": g["coordinates"][0]}]
            elif g["type"] == "LineString":
                els = [{"type": "way", "tags": tags, "geometry": [ll(c) for c in g["coordinates"]]}]
            elif g["type"] == "Polygon":
                els = [{"type": "way", "tags": tags, "geometry": [ll(c) for c in g["coordinates"][0]]}]
            elif g["type"] == "MultiPolygon":
                els = [{"type": "way", "tags": tags, "geometry": [ll(c) for c in poly[0]]} for poly in g["coordinates"]]
            else:
                continue
            for el in els:
                if "building" in tags:
                    _CACHE["buildings"].append(el)
                elif el["type"] == "way" and ("highway" in tags or tags.get("railway") in ("rail", "tram")):
                    # Closed ways (roundabouts) come out of osmium as polygons: keep their ring.
                    if g["type"] == "LineString" or tags.get("area") != "yes":
                        _CACHE["roads"].append(el)
                elif tags.get("natural") == "water" or "waterway" in tags or tags.get("landuse") == "reservoir":
                    if el["type"] == "way":
                        _CACHE["water"].append(el)
                elif el["type"] == "way" and ("landuse" in tags or tags.get("leisure") in ("park", "garden", "pitch", "stadium")
                                              or tags.get("natural") in ("wood", "scrub", "grassland") or tags.get("amenity") == "parking"):
                    if g["type"] != "LineString":
                        _CACHE["land"].append(el)
                if el["type"] == "node" or tags.get("amenity") == "place_of_worship":
                    _CACHE["pois"].append(el)
    return _CACHE[name]


def pts_of(geom):
    return [proj(g["lat"], g["lon"]) for g in geom if g]


def rings_of(el):
    """Outer rings of a way or multipolygon relation, as point lists."""
    if el["type"] == "way":
        g = el.get("geometry")
        return [pts_of(g)] if g and len(g) >= 4 else []
    parts = [pts_of(m["geometry"]) for m in el.get("members", []) if m.get("role") in ("outer", "") and m.get("geometry")]
    rings, cur = [], None
    parts = [p for p in parts if len(p) >= 2]
    while parts:
        if cur is None:
            cur = parts.pop(0)
        if len(cur) >= 4 and close(cur[0], cur[-1]):
            rings.append(cur)
            cur = None
            continue
        for i, p in enumerate(parts):
            if close(cur[-1], p[0]):
                cur = cur + p[1:]
            elif close(cur[-1], p[-1]):
                cur = cur + p[::-1][1:]
            else:
                continue
            parts.pop(i)
            break
        else:
            cur = None  # broken ring: drop it
    if cur and len(cur) >= 4 and close(cur[0], cur[-1]):
        rings.append(cur)
    return rings


def close(a, b):
    return abs(a[0] - b[0]) < 0.05 and abs(a[1] - b[1]) < 0.05


class W:
    def __init__(self):
        self.b = bytearray(b"GTIMAP2\0")

    def u8(self, v):
        self.b += struct.pack("<B", v)

    def u32(self, v):
        self.b += struct.pack("<I", v)

    def f32(self, v):
        self.b += struct.pack("<f", v)

    def s(self, text):
        e = (text or "").encode("utf8")[:255]
        self.u8(len(e))
        self.b += e

    def pts(self, pts):
        self.u32(len(pts))
        for x, z in pts:
            self.b += struct.pack("<ff", x, z)


ROAD = {
    "motorway": (0, 14.0), "trunk": (0, 14.0), "motorway_link": (1, 7.0), "trunk_link": (1, 7.0),
    "primary": (1, 12.0), "primary_link": (1, 7.0), "secondary": (2, 10.0), "secondary_link": (2, 6.5),
    "tertiary": (3, 8.0), "tertiary_link": (3, 6.0), "residential": (4, 6.5), "unclassified": (4, 6.0),
    "living_street": (4, 5.5), "road": (4, 6.0), "service": (5, 4.0), "track": (6, 3.5),
    "pedestrian": (7, 6.0), "footway": (7, 2.2), "path": (7, 1.8), "cycleway": (7, 2.0), "steps": (7, 2.0),
}

LAND = {
    "grass": 0, "park": 0, "garden": 0, "village_green": 0, "recreation_ground": 0,
    "forest": 1, "wood": 1, "farmland": 2, "farmyard": 2, "residential": 3, "industrial": 4,
    "commercial": 4, "retail": 4, "construction": 4, "railway": 4, "parking": 5, "meadow": 6,
    "scrub": 6, "grassland": 6, "brownfield": 6, "greenfield": 6, "cemetery": 7, "pitch": 8,
    "stadium": 8, "orchard": 9, "vineyard": 9, "allotments": 9, "plant_nursery": 9,
}


def main():
    w = W()

    # Roads and rails.
    roads = []
    for el in load("roads"):
        t = el.get("tags", {})
        g = el.get("geometry")
        if not g or len(g) < 2:
            continue
        hw = t.get("highway")
        # Streets being rebuilt are still there to drive on (Piata Traian's edges, for one).
        # New trunk roads and motorways under construction are not built yet: leave them out.
        if hw == "construction" and t.get("construction") not in ("motorway", "trunk", "motorway_link", "trunk_link"):
            hw = t.get("construction")
        if hw in ROAD:
            kind, width = ROAD[hw]
            lanes = t.get("lanes", "")
            if lanes.isdigit() and kind <= 4:
                width = max(width, int(lanes) * 3.3)
            if t.get("area") == "yes":
                continue
        elif t.get("railway") == "rail":
            kind, width = 8, 3.2
        elif t.get("railway") == "tram":
            kind, width = 9, 2.6
        else:
            continue
        surface = t.get("surface", "")
        dirt = 1 if (kind == 6 or surface in ("unpaved", "dirt", "gravel", "ground", "compacted", "earth", "grass")) else 0
        bridge = 1 if t.get("bridge") in ("yes", "viaduct") else 0
        oneway = 1 if t.get("oneway") == "yes" else 0
        for piece in clip_line(pts_of(g)):
            roads.append((kind, width, dirt, bridge, oneway, t.get("name", t.get("ref", "")), piece))
    w.u32(len(roads))
    for kind, width, dirt, bridge, oneway, name, pts in roads:
        w.u8(kind); w.f32(width); w.u8(dirt); w.u8(bridge); w.u8(oneway); w.s(name); w.pts(pts)

    # Buildings.
    bl = []
    seen = set()
    for el in load("buildings"):
        t = el.get("tags", {})
        kind_tag = t.get("building", "yes")
        for ring in rings_of(el):
            cx = sum(p[0] for p in ring) / len(ring)
            cz = sum(p[1] for p in ring) / len(ring)
            k = (round(cx, 1), round(cz, 1), len(ring))
            if not inside((cx, cz)):
                continue
            if k in seen:
                continue  # the same outline mapped twice (way and relation)
            seen.add(k)
            h = height(t, kind_tag, cx, cz, ring)
            kind = {"house": 0, "detached": 0, "semidetached_house": 0, "residential": 0, "terrace": 0, "bungalow": 0,
                    "apartments": 1, "dormitory": 1, "hotel": 1,
                    "industrial": 2, "warehouse": 2, "manufacture": 2, "hangar": 2, "garage": 2, "garages": 2, "shed": 2, "roof": 2,
                    "church": 3, "cathedral": 3, "chapel": 3,
                    "commercial": 4, "retail": 4, "office": 4, "supermarket": 4, "public": 4, "school": 4, "university": 4,
                    "hospital": 4, "civic": 4, "government": 4}.get(kind_tag, 5)
            bl.append((h, kind, ring))
    # Land use, read first: no houses are made up on fields, woods or graves.
    land = []
    for el in load("land"):
        t = el.get("tags", {})
        tag = t.get("landuse") or t.get("leisure") or t.get("natural") or ("parking" if t.get("amenity") == "parking" else None)
        if tag not in LAND:
            continue
        for ring in rings_of(el):
            ring = clip_ring(ring)
            if ring:
                land.append((LAND[tag], ring))
    # Big areas first so small ones paint over them.
    land.sort(key=lambda r: -abs(area(r[1])))

    # Water areas and waterways.
    areas, lines = [], []
    for el in load("water"):
        t = el.get("tags", {})
        if "waterway" in t and el["type"] == "way":
            ww = {"river": 22.0, "canal": 26.0, "stream": 4.0, "drain": 2.5, "ditch": 1.8}.get(t["waterway"], 3.0)
            if t.get("name", "").lower().startswith("bega"):
                ww = 30.0
            g = el.get("geometry")
            if g and len(g) >= 2:
                lines.extend((ww, piece) for piece in clip_line(pts_of(g)))
        else:
            areas.extend(r for r in map(clip_ring, rings_of(el)) if r)

    # No houses on forest, farmland, cemeteries, pitches, orchards, parking or water.
    open_land = [ring for kind, ring in land if kind in (1, 2, 5, 7, 8, 9)] + areas
    settled = [ring for kind, ring in land if kind == 3]
    filled = fill_houses(roads, bl, open_land, settled)
    bl.extend(filled)
    print("generated buildings:", len(filled))
    w.u32(len(bl))
    for h, kind, ring in bl:
        w.f32(h); w.u8(kind); w.pts(ring)

    w.u32(len(areas))
    for ring in areas:
        w.pts(ring)
    w.u32(len(lines))
    for ww, pts in lines:
        w.f32(ww); w.pts(pts)
    w.u32(len(land))
    for kind, ring in land:
        w.u8(kind); w.pts(ring)

    # Points: trees, signals, named places, churches, fuel.
    trees, signals, places = [], [], []
    for el in load("pois"):
        t = el.get("tags", {})
        if el["type"] == "node":
            p = proj(el["lat"], el["lon"])
        elif el.get("geometry"):
            ps = pts_of(el["geometry"])
            p = (sum(q[0] for q in ps) / len(ps), sum(q[1] for q in ps) / len(ps))
        else:
            continue
        if not inside(p):
            continue
        if t.get("natural") == "tree":
            trees.append(p)
        elif t.get("highway") == "traffic_signals":
            signals.append(p)
        elif t.get("name") and (t.get("place") in ("city", "town", "village", "suburb", "quarter", "neighbourhood", "hamlet")):
            places.append((t["name"], t.get("place"), p))
    w.u32(len(trees))
    for x, z in trees:
        w.f32(x); w.f32(z)
    w.u32(len(signals))
    for x, z in signals:
        w.f32(x); w.f32(z)
    w.u32(len(places))
    for name, kind, (x, z) in places:
        w.s(name); w.s(kind); w.f32(x); w.f32(z)

    # Speed humps and tables.
    calming = []
    for t, p in calming_points():
        if inside(p) and all(math.hypot(p[0] - q[0], p[1] - q[1]) > 6.0 for _, q in calming):
            calming.append((t, p))
    w.u32(len(calming))
    for t, (x, z) in calming:
        w.u8(t); w.f32(x); w.f32(z)

    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    open(OUT, "wb").write(w.b)
    print(f"roads {len(roads)}  buildings {len(bl)}  water {len(areas)}+{len(lines)}  land {len(land)}  "
          f"trees {len(trees)}  signals {len(signals)}  places {len(places)}  bumps {len(calming)}  -> {len(w.b) / 1e6:.1f} MB")


def calming_points():
    """(0 table | 1 hump, position) for every traffic_calming feature. They are read straight
    from the export because load() files them under roads or points depending on other tags."""
    for line in open(os.path.join(ROOT, "data", "tm.geojsonseq")):
        if '"traffic_calming"' not in line:
            continue
        f = json.loads(line.strip().lstrip("\x1e"))
        kind = {"table": 0, "bump": 1, "hump": 1}.get(f["properties"].get("traffic_calming"))
        g = f["geometry"]
        if kind is None or g["type"] not in ("Point", "LineString"):
            continue
        c = g["coordinates"]
        if g["type"] == "LineString":
            c = [(c[0][i] + c[-1][i]) / 2 for i in (0, 1)] if len(c) == 2 else c[len(c) // 2]
        yield kind, proj(c[1], c[0])


def fill_houses(roads, bl, open_land, settled):
    """OSM lacks many house outlines. Line village streets that have room beside them with
    plausible plots: a house 3-8 m behind the plot line, sometimes with a garage beside it,
    and sheds or a summer kitchen at the back of the yard. Plots are left empty here and
    there, as in the real village."""
    import random
    rnd = random.Random(7)
    G = 40.0
    key = lambda x, z: (int(math.floor(x / G)), int(math.floor(z / G)))
    occ = {}
    home = HOME
    for _h, _k, ring in bl:
        cx = sum(p[0] for p in ring) / len(ring)
        cz = sum(p[1] for p in ring) / len(ring)
        r = max(math.hypot(p[0] - cx, p[1] - cz) for p in ring)
        occ.setdefault(key(cx, cz), []).append((cx, cz, r))
    segs = {}
    for kind, width, _d, _b, _o, _n, pts in roads:
        if kind > 6:
            continue
        for a, b in zip(pts, pts[1:]):
            steps = int(math.hypot(b[0] - a[0], b[1] - a[1]) / G) + 1
            cells = {key(a[0] + (b[0] - a[0]) * i / steps, a[1] + (b[1] - a[1]) * i / steps) for i in range(steps + 1)}
            for k in cells:
                segs.setdefault(k, []).append((a, b, width))
    def boxed(rings):
        return [(min(p[0] for p in r), min(p[1] for p in r), max(p[0] for p in r), max(p[1] for p in r), r) for r in rings]

    def within(p, areas):
        return any(x0 <= p[0] <= x1 and z0 <= p[1] <= z1 and in_ring(p, r) for x0, z0, x1, z1, r in areas)

    fields, homes = boxed(open_land), boxed(settled)
    mapped = [(sum(q[0] for q in r) / len(r), sum(q[1] for q in r) / len(r)) for _h, _k, r in bl]
    real = {}
    for x, z in mapped:
        real.setdefault((int(x // 90), int(z // 90)), []).append((x, z))

    def in_village(x, z):
        """Inside a mapped residential area, or next to houses that are on the map."""
        if within((x, z), homes):
            return True
        kx, kz = int(x // 90), int(z // 90)
        return any(math.hypot(bx - x, bz - z) < 70.0 for dx in (-1, 0, 1) for dz in (-1, 0, 1) for bx, bz in real.get((kx + dx, kz + dz), ()))

    def near_building(x, z, rad):
        kx, kz = key(x, z)
        for dx in (-1, 0, 1):
            for dz in (-1, 0, 1):
                for cx, cz, r in occ.get((kx + dx, kz + dz), ()):
                    if math.hypot(cx - x, cz - z) < rad + r:
                        return True
        return False

    def near_road(x, z, rad):
        kx, kz = key(x, z)
        for dx in (-1, 0, 1):
            for dz in (-1, 0, 1):
                for a, b, width in segs.get((kx + dx, kz + dz), ()):
                    abx, abz = b[0] - a[0], b[1] - a[1]
                    l2 = abx * abx + abz * abz or 1e-9
                    t = max(0.0, min(1.0, ((x - a[0]) * abx + (z - a[1]) * abz) / l2))
                    if math.hypot(a[0] + abx * t - x, a[1] + abz * t - z) < rad + width / 2:
                        return True
        return False

    out = []

    def add(cx, cz, ux, uz, w, d, h, kind, gap):
        """A w (along the street) by d rectangle, if it keeps clear of buildings, roads,
        open land and the optional local pin."""
        rad = math.hypot(w, d) / 2
        # Circles around the rectangles would keep neighbours too far apart: shrink a little.
        if near_building(cx, cz, rad * 0.8 + gap) or near_road(cx, cz, min(w, d) / 2 + 2.2):
            return False
        if not inside((cx, cz)) or home and math.hypot(cx - home[0], cz - home[1]) < 13.0 + rad:
            return False
        if within((cx, cz), fields):
            return False
        nx, nz = -uz, ux
        ring = [(cx + ux * sx * w / 2 + nx * sz * d / 2, cz + uz * sx * w / 2 + nz * sz * d / 2)
                for sx, sz in ((-1, -1), (1, -1), (1, 1), (-1, 1), (-1, -1))]
        out.append((h, kind, ring))
        occ.setdefault(key(cx, cz), []).append((cx, cz, rad * 0.8))
        return True

    for kind, width, dirt, _b, _o, _n, pts in roads:
        if kind not in (2, 3, 4):
            continue
        paved = min(width, {2: 6.4, 3: 6.0, 4: 5.6}[kind])
        # Distance walked along the whole road, so short segments still get plots.
        next_plot, walked = {-1: 9.0, 1: 15.0}, 0.0
        for a, b in zip(pts, pts[1:]):
            L = math.hypot(b[0] - a[0], b[1] - a[1])
            if L < 0.5:
                continue
            ux, uz = (b[0] - a[0]) / L, (b[1] - a[1]) / L
            nx, nz = -uz, ux
            for side in (-1, 1):
                while next_plot[side] < walked + L:
                    t = next_plot[side] - walked
                    if rnd.random() < (0.3 if dirt else 0.11):
                        # An unbuilt plot or two.
                        next_plot[side] += rnd.choice((18.0, 20.0, 38.0, 60.0))
                        continue
                    next_plot[side] += rnd.uniform(18.0, 24.0)
                    w = rnd.uniform(8.5, 12.5)
                    d = rnd.uniform(8.0, 11.5)
                    # The plot line (fence) is ~3 m off the asphalt; the house stands 3-8 m behind it.
                    off = side * (paved / 2 + 3.0 + rnd.uniform(3.0, 8.0) + d / 2)
                    cx, cz = a[0] + ux * t + nx * off, a[1] + uz * t + nz * off
                    if not in_village(cx, cz):
                        continue
                    two = rnd.random() < 0.5
                    if not add(cx, cz, ux, uz, w, d, rnd.uniform(5.8, 6.4) if two else rnd.uniform(3.2, 3.8), 0, 1.6):
                        continue
                    if rnd.random() < 0.3:
                        # A garage beside the house, set a little further back.
                        gw = rnd.uniform(3.6, 5.0)
                        along = rnd.choice((-1, 1)) * (w / 2 + gw / 2 + 0.3)
                        off2 = off + side * 1.5
                        add(a[0] + ux * (t + along) + nx * off2, a[1] + uz * (t + along) + nz * off2, ux, uz,
                            gw, rnd.uniform(5.2, 6.5), rnd.uniform(2.6, 2.9), 6, -1.0)
                    for chance, back in ((0.6, 7.0), (0.25, 14.0)):
                        if rnd.random() < chance:
                            # Sheds and summer kitchens across the yard.
                            off3 = off + side * (d / 2 + back + rnd.uniform(-1.0, 3.0))
                            s3 = t + rnd.uniform(-5.0, 5.0)
                            add(a[0] + ux * s3 + nx * off3, a[1] + uz * s3 + nz * off3, ux, uz,
                                rnd.uniform(3.5, 7.0), rnd.uniform(3.0, 4.5), rnd.uniform(2.4, 3.0), 6, 0.4)
            walked += L
    return out


def area(ring):
    return 0.5 * sum(ring[i][0] * ring[i - 1][1] - ring[i - 1][0] * ring[i][1] for i in range(len(ring)))


def height(t, kind, cx, cz, ring):
    h = t.get("height", "").replace("m", "").strip()
    try:
        return max(2.5, float(h))
    except ValueError:
        pass
    lv = t.get("building:levels", "")
    try:
        # Eave height; the roof goes on top.
        return float(lv) * 2.9 + 0.5
    except ValueError:
        pass
    footprint = abs(area(ring))
    if kind in ("garage", "garages", "shed", "roof", "carport", "kiosk") or footprint < 45:
        return 2.7
    if kind in ("church", "cathedral", "chapel"):
        return 8.0
    if kind in ("industrial", "warehouse", "manufacture", "hangar"):
        return 6.0
    if kind in ("apartments", "dormitory"):
        return 9.0
    # Village houses: one or two storeys, picked by where they stand. Big halls are single.
    if footprint > 350:
        return 4.6
    return (3.3, 3.6, 5.9, 6.2)[int(abs(cx * 7.3 + cz * 13.1)) % 4]


if __name__ == "__main__":
    main()
