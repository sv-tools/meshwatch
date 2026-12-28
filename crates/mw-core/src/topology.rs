use crate::asset::{MeshPrimitive, TopologyStats};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// Fast non-cryptographic FxHash for internal geometry/topology tables (zero external deps).
#[derive(Default)]
pub struct FxHasher {
    hash: u64,
}

impl FxHasher {
    const K: u64 = 0x517c_c1b7_2722_0a95;

    #[inline]
    fn add_word(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(Self::K);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }

    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while bytes.len() >= 8 {
            let (chunk, rest) = bytes.split_at(8);
            self.add_word(u64::from_ne_bytes(chunk.try_into().unwrap()));
            bytes = rest;
        }
        if bytes.len() >= 4 {
            let (chunk, rest) = bytes.split_at(4);
            self.add_word(u32::from_ne_bytes(chunk.try_into().unwrap()) as u64);
            bytes = rest;
        }
        if bytes.len() >= 2 {
            let (chunk, rest) = bytes.split_at(2);
            self.add_word(u16::from_ne_bytes(chunk.try_into().unwrap()) as u64);
            bytes = rest;
        }
        if let Some(&b) = bytes.first() {
            self.add_word(b as u64);
        }
    }

    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add_word(i as u64);
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add_word(i);
    }

    #[inline]
    fn write_i64(&mut self, i: i64) {
        self.add_word(i as u64);
    }

    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add_word(i as u64);
    }
}

pub type FxBuildHasher = BuildHasherDefault<FxHasher>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct QuantizedPos(i64, i64, i64);

#[inline(always)]
fn quantize(pos: [f32; 3], inv_epsilon: f64) -> QuantizedPos {
    QuantizedPos(
        (pos[0] as f64 * inv_epsilon).round() as i64,
        (pos[1] as f64 * inv_epsilon).round() as i64,
        (pos[2] as f64 * inv_epsilon).round() as i64,
    )
}

#[inline(always)]
fn pack_edge(a: u32, b: u32) -> u64 {
    let (lo, hi) = if a < b { (a, b) } else { (b, a) };
    ((lo as u64) << 32) | (hi as u64)
}

#[inline(always)]
fn unpack_edge(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, packed as u32)
}

/// Analyzes triangle mesh topology across all primitives after welding vertices by position.
///
/// Welding prevents UV seams and hard-normal vertex splits (e.g. a standard 24-vertex cube)
/// from falsely reporting open boundary edges.
pub fn analyze_topology(primitives: &[MeshPrimitive], weld_epsilon_meters: f32) -> TopologyStats {
    let epsilon = (weld_epsilon_meters as f64).max(1e-7);
    let inv_epsilon = 1.0 / epsilon;

    let total_verts: usize = primitives.iter().map(|p| p.vertices.len()).sum();
    let total_tris: usize = primitives.iter().map(|p| p.indices.len() / 3).sum();
    let max_prim_verts: usize = primitives
        .iter()
        .map(|p| p.vertices.len())
        .max()
        .unwrap_or(0);

    let mut pos_to_id: HashMap<QuantizedPos, u32, FxBuildHasher> =
        HashMap::with_capacity_and_hasher(total_verts, FxBuildHasher::default());
    let mut id_to_pos: Vec<[f32; 3]> = Vec::with_capacity(total_verts);
    let mut edge_counts: HashMap<u64, u32, FxBuildHasher> = HashMap::with_capacity_and_hasher(
        total_tris.saturating_mul(3) / 2 + 16,
        FxBuildHasher::default(),
    );
    let mut local_to_welded: Vec<u32> = Vec::with_capacity(max_prim_verts);

    let mut vertex_count = 0usize;
    let mut triangle_count = 0usize;
    let mut degenerate_triangle_count = 0usize;

    for prim in primitives {
        vertex_count += prim.vertices.len();

        local_to_welded.clear();
        for v in &prim.vertices {
            let key = quantize(v.position, inv_epsilon);
            let id = *pos_to_id.entry(key).or_insert_with(|| {
                let next = id_to_pos.len() as u32;
                id_to_pos.push(v.position);
                next
            });
            local_to_welded.push(id);
        }

        for tri in prim.indices.as_chunks::<3>().0 {
            triangle_count += 1;
            let Some(&a) = local_to_welded.get(tri[0] as usize) else {
                continue;
            };
            let Some(&b) = local_to_welded.get(tri[1] as usize) else {
                continue;
            };
            let Some(&c) = local_to_welded.get(tri[2] as usize) else {
                continue;
            };

            if a == b || b == c || c == a {
                degenerate_triangle_count += 1;
                continue;
            }

            *edge_counts.entry(pack_edge(a, b)).or_insert(0) += 1;
            *edge_counts.entry(pack_edge(b, c)).or_insert(0) += 1;
            *edge_counts.entry(pack_edge(c, a)).or_insert(0) += 1;
        }
    }

    let mut open_edge_count = 0usize;
    let mut non_manifold_edge_count = 0usize;
    let mut open_edge_segments = Vec::new();
    let mut non_manifold_edge_segments = Vec::new();

    for (&edge, &count) in &edge_counts {
        if count == 1 {
            let (u, v) = unpack_edge(edge);
            open_edge_count += 1;
            open_edge_segments.push((id_to_pos[u as usize], id_to_pos[v as usize]));
        } else if count > 2 {
            let (u, v) = unpack_edge(edge);
            non_manifold_edge_count += 1;
            non_manifold_edge_segments.push((id_to_pos[u as usize], id_to_pos[v as usize]));
        }
    }

    TopologyStats {
        vertex_count,
        welded_vertex_count: id_to_pos.len(),
        triangle_count,
        unique_edge_count: edge_counts.len(),
        open_edge_count,
        non_manifold_edge_count,
        degenerate_triangle_count,
        open_edge_segments,
        non_manifold_edge_segments,
    }
}
