use crate::asset::{MeshPrimitive, TopologyStats};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct QuantizedPos(i64, i64, i64);

fn quantize(pos: [f32; 3], inv_epsilon: f64) -> QuantizedPos {
    QuantizedPos(
        (pos[0] as f64 * inv_epsilon).round() as i64,
        (pos[1] as f64 * inv_epsilon).round() as i64,
        (pos[2] as f64 * inv_epsilon).round() as i64,
    )
}

/// Analyzes triangle mesh topology across all primitives after welding vertices by position.
///
/// Welding prevents UV seams and hard-normal vertex splits (e.g. a standard 24-vertex cube)
/// from falsely reporting open boundary edges.
pub fn analyze_topology(primitives: &[MeshPrimitive], weld_epsilon_meters: f32) -> TopologyStats {
    let epsilon = (weld_epsilon_meters as f64).max(1e-7);
    let inv_epsilon = 1.0 / epsilon;

    let mut pos_to_id: HashMap<QuantizedPos, u32> = HashMap::new();
    let mut id_to_pos: Vec<[f32; 3]> = Vec::new();
    let mut edge_counts: HashMap<(u32, u32), u32> = HashMap::new();

    let mut vertex_count = 0usize;
    let mut triangle_count = 0usize;
    let mut degenerate_triangle_count = 0usize;

    for prim in primitives {
        vertex_count += prim.vertices.len();

        let mut local_to_welded = Vec::with_capacity(prim.vertices.len());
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

            for (u, v) in [(a, b), (b, c), (c, a)] {
                let edge = if u < v { (u, v) } else { (v, u) };
                *edge_counts.entry(edge).or_insert(0) += 1;
            }
        }
    }

    let mut open_edge_count = 0usize;
    let mut non_manifold_edge_count = 0usize;
    let mut open_edge_segments = Vec::new();
    let mut non_manifold_edge_segments = Vec::new();

    for (&(u, v), &count) in &edge_counts {
        if count == 1 {
            open_edge_count += 1;
            open_edge_segments.push((id_to_pos[u as usize], id_to_pos[v as usize]));
        } else if count > 2 {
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
