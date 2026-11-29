"""Turns the OpenStreetMap downloads in data/osm/ into assets/map.bin, the game's map.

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
CENTRE = (45.7575, 21.2290)  # Piata Unirii: the old town


def proj(lat, lon):
    return ((lon - LON0) * KX, -(lat - LAT0) * KZ)


UNIRII = proj(45.7577, 21.2291)


def is_village(x, z, villages):
    """Village or city? Keep in step with village_rule() in src/map.rs."""
    d = math.hypot(x - UNIRII[0], z - UNIRII[1])
    return d > 4900 or (d > 3800 and any(math.hypot(x - vx, z - vz) < 1800 for vx, vz in villages))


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
    villages = [proj(el["lat"], el["lon"]) for el in load("pois")
                if el["type"] == "node" and el["tags"].get("place") in ("village", "hamlet")]

    # Roads and rails.
    roads = []
    for el in load("roads"):
        t = el.get("tags", {})
        g = el.get("geometry")
        if not g or len(g) < 2:
            continue
        hw = t.get("highway")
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
        roads.append((kind, width, dirt, bridge, oneway, t.get("name", t.get("ref", "")), pts_of(g)))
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
            if k in seen:
                continue  # the same outline mapped twice (way and relation)
            seen.add(k)
            h = height(t, kind_tag, cx, cz, ring, villages)
            kind = {"house": 0, "detached": 0, "semidetached_house": 0, "residential": 0, "terrace": 0, "bungalow": 0,
                    "apartments": 1, "dormitory": 1, "hotel": 1,
                    "industrial": 2, "warehouse": 2, "manufacture": 2, "hangar": 2, "garage": 2, "garages": 2, "shed": 2, "roof": 2,
                    "church": 3, "cathedral": 3, "chapel": 3,
                    "commercial": 4, "retail": 4, "office": 4, "supermarket": 4, "public": 4, "school": 4, "university": 4,
                    "hospital": 4, "civic": 4, "government": 4}.get(kind_tag, 5)
            bl.append((h, kind, ring))
    filled = fill_houses(roads, bl, villages)
    bl.extend(filled)
    print("generated houses:", len(filled))
    w.u32(len(bl))
    for h, kind, ring in bl:
        w.f32(h); w.u8(kind); w.pts(ring)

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
                lines.append((ww, pts_of(g)))
        else:
            areas.extend(rings_of(el))
    w.u32(len(areas))
    for ring in areas:
        w.pts(ring)
    w.u32(len(lines))
    for ww, pts in lines:
        w.f32(ww); w.pts(pts)

    # Land use.
    land = []
    for el in load("land"):
        t = el.get("tags", {})
        tag = t.get("landuse") or t.get("leisure") or t.get("natural") or ("parking" if t.get("amenity") == "parking" else None)
        if tag not in LAND:
            continue
        for ring in rings_of(el):
            land.append((LAND[tag], ring))
    # Big areas first so small ones paint over them.
    land.sort(key=lambda r: -abs(area(r[1])))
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
        if all(math.hypot(p[0] - q[0], p[1] - q[1]) > 6.0 for _, q in calming):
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


def fill_houses(roads, bl, villages):
    """OSM lacks many house outlines (Mosnita above all). Line residential streets that have
    no buildings beside them with plausible detached houses: one plot every ~17 m per side."""
    import random
    rnd = random.Random(7)
    G = 40.0
    key = lambda x, z: (int(math.floor(x / G)), int(math.floor(z / G)))
    occ = {}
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
            for k in {key(*a), key(*b), key((a[0] + b[0]) / 2, (a[1] + b[1]) / 2)}:
                segs.setdefault(k, []).append((a, b, width))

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

    def add(cx, cz, ux, uz, w, d, h, kind, gap):
        """A w (along the street) by d rectangle, if it keeps clear of buildings and roads."""
        rad = math.hypot(w, d) / 2
        if near_building(cx, cz, rad + gap) or near_road(cx, cz, rad + 1.0):
            return False
        nx, nz = -uz, ux
        ring = [(cx + ux * sx * w / 2 + nx * sz * d / 2, cz + uz * sx * w / 2 + nz * sz * d / 2)
                for sx, sz in ((-1, -1), (1, -1), (1, 1), (-1, 1), (-1, -1))]
        out.append((h, kind, ring))
        occ.setdefault(key(cx, cz), []).append((cx, cz, rad))
        return True

    out = []
    for kind, width, dirt, _b, _o, _n, pts in roads:
        if kind != 4 or dirt:
            continue
        for a, b in zip(pts, pts[1:]):
            L = math.hypot(b[0] - a[0], b[1] - a[1])
            if L < 12:
                continue
            ux, uz = (b[0] - a[0]) / L, (b[1] - a[1]) / L
            nx, nz = -uz, ux
            village = is_village((a[0] + b[0]) / 2, (a[1] + b[1]) / 2, villages)
            # Plots still unbuilt on each side: village streets have whole fields between houses.
            skip = {-1: 0, 1: 0}
            t = 8.0
            while t < L - 8.0:
                for side in (-1, 1):
                    if village:
                        if skip[side] > 0:
                            skip[side] -= 1
                            continue
                        if rnd.random() < 0.13:
                            skip[side] = rnd.choice((0, 0, 1, 2))
                            continue
                        w = rnd.uniform(8.0, 12.5)
                        d = rnd.uniform(8.0, 12.0)
                        # The plot line (fence) is ~3 m off the asphalt; the house stands 3-8 m behind it.
                        back = min(width, 5.6) / 2 + 3.0 + rnd.uniform(3.0, 8.0)
                        h = rnd.choice((3.4, 3.5, 3.7, 5.9, 6.1, 6.3))
                    else:
                        if rnd.random() < 0.12:
                            continue  # an empty plot now and then
                        w = rnd.uniform(8.5, 12.0)
                        d = rnd.uniform(9.0, 13.0)
                        back = width / 2 + rnd.uniform(4.0, 7.0)
                        h = rnd.choice((4.2, 4.6, 5.0, 6.5, 7.5))
                    off = side * (back + d / 2)
                    s = t + (rnd.uniform(-2.0, 2.0) if village else 0.0)
                    cx, cz = a[0] + ux * s + nx * off, a[1] + uz * s + nz * off
                    if add(cx, cz, ux, uz, w, d, h, 0, 2.0) and village and rnd.random() < 0.25:
                        # A garage or summer kitchen at the back of the yard.
                        off2 = off + side * (d / 2 + rnd.uniform(5.0, 9.0))
                        s2 = s + rnd.uniform(-3.0, 3.0)
                        add(a[0] + ux * s2 + nx * off2, a[1] + uz * s2 + nz * off2, ux, uz,
                            rnd.uniform(4.0, 6.5), rnd.uniform(3.5, 5.5), 2.8, 5, 1.0)
                t += rnd.uniform(18.0, 25.0) if village else rnd.uniform(15.0, 19.0)
    return out


def area(ring):
    return 0.5 * sum(ring[i][0] * ring[i - 1][1] - ring[i - 1][0] * ring[i][1] for i in range(len(ring)))


def height(t, kind, cx, cz, ring, villages):
    h = t.get("height", "").replace("m", "").strip()
    try:
        return max(2.5, float(h))
    except ValueError:
        pass
    lv = t.get("building:levels", "")
    try:
        levels = float(lv)
        return levels * 3.1 + 1.2 + (2.0 if t.get("roof:shape") not in (None, "flat") else 0.0)
    except ValueError:
        pass
    footprint = abs(area(ring))
    if kind in ("garage", "garages", "shed", "roof", "carport", "kiosk"):
        return 3.0
    # Untagged village houses: one or two storeys, picked by where they stand.
    if is_village(cx, cz, villages) and (kind in ("house", "detached", "semidetached_house", "bungalow", "terrace", "residential")
                                         or (kind == "yes" and footprint < 350)):
        if footprint < 45:
            return 2.8
        return (3.4, 3.6, 5.9, 6.2)[int(abs(cx * 7.3 + cz * 13.1)) % 4]
    cxz = proj(*CENTRE)
    d = math.hypot(cx - cxz[0], cz - cxz[1])
    if kind in ("house", "detached", "semidetached_house", "bungalow", "terrace"):
        return 5.0 if footprint < 140 else 6.8
    if kind in ("church", "cathedral"):
        return 18.0
    if kind in ("industrial", "warehouse", "manufacture", "hangar"):
        return 9.0
    if kind in ("apartments", "dormitory"):
        # Socialist-era blocks: big footprints are usually ten storeys, the rest five.
        return 31.0 if footprint > 1200 else 15.5
    if d < 1300:
        return 14.0 if footprint > 150 else 10.0  # old town: three or four storeys
    if footprint > 2500:
        return 10.0
    return 6.5 if footprint < 250 else 9.0


if __name__ == "__main__":
    main()
