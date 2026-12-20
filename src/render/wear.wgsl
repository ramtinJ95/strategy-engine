struct Tile {
    origin: vec2i,
    level: u32,
    pad: u32,
    grades: array<u32,576>,
}
struct Wear {
    decks: array<vec4f,16>,
    tiles: array<Tile>,
}
@group(0) @binding(6) var<storage, read> wear: Wear;

fn worn_surface(s: Surface) -> Surface {
    var face = s;
    let tag = s.finish_flags;
    if tag >= 128u && tag < 256u {
        // Low three bits: ground plain, span meadow/road, unused,
        // span tread, ground meadow/road/scree. Bits 3..6: span index.
        let kind = tag & 7u;
        face.finish_flags = array(PLAIN, GRASS, 2u, 0u, 4u, GRASS, 2u, SCREE)[kind];
        let xz = s.relative.xz + scene.origin;
        let index = (tag >> 3u) & 15u;
        let deck = wear.decks[index];
        // The shoulder mesh includes the bank; grade strokes straddle
        // the same closed rim. Treads belong to the span past the rim.
        let on_deck = all(xz >= deck.xy) && all(xz <= deck.zw);
        let level = select(0u, index+1u, kind == 4u || ((kind == 1u || kind == 2u) && on_deck));
        for (var i = 0u; i < arrayLength(&wear.tiles); i++) {
            let p = vec2i(floor(xz)) - wear.tiles[i].origin;
            if level == wear.tiles[i].level && all(p >= vec2i(0)) && all(p < vec2i(48)) {
                let cell = u32(p.y * 48 + p.x);
                let word = wear.tiles[i].grades[cell / 4u];
                // Tile uploads four grade bytes per little-endian word.
                let grade = (word >> (8u * (cell % 4u))) & 255u;
                const worn = vec3f(0.26, 0.17, 0.10);
                const strength = 0.25;
                face.pigment = mix(s.pigment, worn, strength * f32(grade));
                break;
            }
        }
    }
    return face;
}
