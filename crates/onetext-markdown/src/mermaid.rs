//! Pure-Rust native Mermaid diagram parser and deterministic layout engine.
//!
//! Supports:
//! - `flowchart` / `graph` (`TD`, `TB`, `BT`, `LR`, `RL`) including `subgraph ... end` containers
//!   and edges referencing either node IDs or subgraph IDs.
//! - `sequenceDiagram` with `participant`/`actor` declarations, aliases, solid/dashed arrows,
//!   and self-loop messages.
//! - `stateDiagram` / `stateDiagram-v2` transitions (`[*]` start/end circles).
//!
//! Returns `None` for empty or unsupported diagram types (e.g. `pie`, `gantt`) so callers
//! gracefully fall back to syntax-highlighted code blocks.

use std::collections::HashMap;

use unicode_width::UnicodeWidthChar;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MermaidDiagramKind {
    Flowchart,
    Sequence,
    State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MermaidNodeShape {
    Rect,
    Rounded,
    Stadium,
    Diamond,
    Circle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MermaidEdgeStyle {
    Solid,
    Dashed,
    Thick,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MermaidSubgraphBox {
    pub id: String,
    pub title: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub accent_idx: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MermaidNodeBox {
    pub id: String,
    pub label_lines: Vec<String>,
    pub shape: MermaidNodeShape,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub accent_idx: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MermaidEdgePath {
    pub points: Vec<(f32, f32)>,
    pub label: Option<String>,
    pub label_pos: (f32, f32),
    pub style: MermaidEdgeStyle,
    pub arrow_end: bool,
    pub arrow_start: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MermaidLifeline {
    pub x: f32,
    pub y_start: f32,
    pub y_end: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MermaidLayout {
    pub kind: MermaidDiagramKind,
    pub width: f32,
    pub height: f32,
    pub subgraphs: Vec<MermaidSubgraphBox>,
    pub nodes: Vec<MermaidNodeBox>,
    pub edges: Vec<MermaidEdgePath>,
    pub lifelines: Vec<MermaidLifeline>,
}

/// Parses and lays out a Mermaid source snippet into deterministic pixel coordinates.
pub fn parse_and_layout_mermaid(source: &str) -> Option<MermaidLayout> {
    let lines: Vec<&str> = source
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("%%"))
        .collect();
    let header = *lines.first()?;
    let lower = header.to_ascii_lowercase();

    if lower.starts_with("flowchart") || lower.starts_with("graph") {
        let dir_tok = header
            .split_whitespace()
            .nth(1)
            .unwrap_or("TD")
            .to_ascii_uppercase();
        let dir = FlowDir::from_tag(&dir_tok);
        layout_flowchart(&lines[1..], dir, MermaidDiagramKind::Flowchart)
    } else if lower.starts_with("statediagram") {
        layout_state_diagram(&lines[1..])
    } else if lower.starts_with("sequencediagram") {
        layout_sequence(&lines[1..])
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FlowDir {
    TD,
    BT,
    LR,
    RL,
}

impl FlowDir {
    fn from_tag(tag: &str) -> Self {
        match tag {
            "BT" => Self::BT,
            "LR" => Self::LR,
            "RL" => Self::RL,
            _ => Self::TD,
        }
    }

    fn is_horizontal(self) -> bool {
        matches!(self, Self::LR | Self::RL)
    }
}

#[derive(Clone, Debug)]
struct RawNode {
    id: String,
    label: String,
    shape: MermaidNodeShape,
    subgraph: Option<usize>,
    accent_idx: usize,
}

#[derive(Clone, Debug)]
struct RawSubgraph {
    id: String,
    title: String,
    nodes: Vec<String>,
    accent_idx: usize,
}

#[derive(Clone, Debug)]
struct RawEdge {
    from: String,
    to: String,
    label: Option<String>,
    style: MermaidEdgeStyle,
    arrow_end: bool,
    arrow_start: bool,
}

fn layout_state_diagram(body: &[&str]) -> Option<MermaidLayout> {
    let mut converted: Vec<String> = Vec::with_capacity(body.len());
    let mut star_counter = 0usize;
    for &line in body {
        if line.starts_with("note ") || line.starts_with("Note ") || line == "end" {
            continue;
        }
        if let Some((lhs, rhs)) = line.split_once("-->") {
            let (to_raw, lbl) = if let Some((t, l)) = rhs.split_once(':') {
                (t.trim(), Some(l.trim()))
            } else {
                (rhs.trim(), None)
            };
            let from_tok = if lhs.trim() == "[*]" {
                star_counter += 1;
                format!("__start_{star_counter}((●))")
            } else {
                lhs.trim().to_string()
            };
            let to_tok = if to_raw == "[*]" {
                star_counter += 1;
                format!("__end_{star_counter}((◎))")
            } else {
                to_raw.to_string()
            };
            if let Some(l) = lbl {
                converted.push(format!("{from_tok} -->|{l}| {to_tok}"));
            } else {
                converted.push(format!("{from_tok} --> {to_tok}"));
            }
        }
    }
    let refs: Vec<&str> = converted.iter().map(String::as_str).collect();
    layout_flowchart(&refs, FlowDir::TD, MermaidDiagramKind::State)
}

fn layout_flowchart(
    body: &[&str],
    dir: FlowDir,
    kind: MermaidDiagramKind,
) -> Option<MermaidLayout> {
    let mut nodes: Vec<RawNode> = Vec::new();
    let mut node_map: HashMap<String, usize> = HashMap::new();
    let mut subgraphs: Vec<RawSubgraph> = Vec::new();
    let mut sg_map: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<RawEdge> = Vec::new();
    let mut sg_stack: Vec<usize> = Vec::new();

    let register_node = |id: String,
                         label_opt: Option<String>,
                         shape_opt: Option<MermaidNodeShape>,
                         nodes: &mut Vec<RawNode>,
                         node_map: &mut HashMap<String, usize>,
                         subgraphs: &mut [RawSubgraph],
                         sg_map: &HashMap<String, usize>,
                         sg_stack: &[usize]| {
        if sg_map.contains_key(&id) {
            return;
        }
        let cur_sg = sg_stack.last().copied();
        if let Some(&idx) = node_map.get(&id) {
            if let Some(lbl) = label_opt {
                nodes[idx].label = lbl;
            }
            if let Some(sh) = shape_opt {
                nodes[idx].shape = sh;
            }
            if nodes[idx].subgraph.is_none() && let Some(sg) = cur_sg {
                nodes[idx].subgraph = Some(sg);
                nodes[idx].accent_idx = subgraphs[sg].accent_idx;
                if !subgraphs[sg].nodes.contains(&id) {
                    subgraphs[sg].nodes.push(id);
                }
            }
        } else {
            let accent_idx = cur_sg.map_or(nodes.len() % 6, |sg| subgraphs[sg].accent_idx);
            let idx = nodes.len();
            let label = label_opt.unwrap_or_else(|| id.clone());
            let shape = shape_opt.unwrap_or(MermaidNodeShape::Rounded);
            nodes.push(RawNode {
                id: id.clone(),
                label,
                shape,
                subgraph: cur_sg,
                accent_idx,
            });
            node_map.insert(id.clone(), idx);
            if let Some(sg) = cur_sg && !subgraphs[sg].nodes.contains(&id) {
                subgraphs[sg].nodes.push(id);
            }
        }
    };

    for &line in body {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("classDef ")
            || trimmed.starts_with("class ")
            || trimmed.starts_with("style ")
            || trimmed.starts_with("linkStyle ")
            || trimmed.starts_with("click ")
            || trimmed.starts_with("direction ")
        {
            continue;
        }
        if trimmed == "end" {
            sg_stack.pop();
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("subgraph ") {
            let (sg_id, sg_title) = parse_subgraph_header(rest.trim());
            let sg_idx = subgraphs.len();
            let accent_idx = sg_idx % 6;
            subgraphs.push(RawSubgraph {
                id: sg_id.clone(),
                title: sg_title,
                nodes: Vec::new(),
                accent_idx,
            });
            sg_map.insert(sg_id, sg_idx);
            sg_stack.push(sg_idx);
            continue;
        }

        // Parse node / edge chain (e.g. `A["Start"] -->|go| B --> C`)
        let parts = split_edge_chain(trimmed);
        if parts.is_empty() {
            continue;
        }

        let (first_id, first_lbl, first_sh) = parse_node_token(parts[0].0);
        if !first_id.is_empty() {
            register_node(
                first_id.clone(),
                first_lbl,
                first_sh,
                &mut nodes,
                &mut node_map,
                &mut subgraphs,
                &sg_map,
                &sg_stack,
            );
        }

        let mut prev_id = first_id;
        for (tok, edge_opt) in parts.into_iter().skip(1) {
            let (cur_id, cur_lbl, cur_sh) = parse_node_token(tok);
            if cur_id.is_empty() {
                continue;
            }
            register_node(
                cur_id.clone(),
                cur_lbl,
                cur_sh,
                &mut nodes,
                &mut node_map,
                &mut subgraphs,
                &sg_map,
                &sg_stack,
            );
            if let Some((style, arrow_start, arrow_end, lbl)) = edge_opt
                && !prev_id.is_empty()
            {
                edges.push(RawEdge {
                    from: prev_id,
                    to: cur_id.clone(),
                    label: lbl,
                    style,
                    arrow_end,
                    arrow_start,
                });
            }
            prev_id = cur_id;
        }
    }

    if nodes.is_empty() && subgraphs.is_empty() {
        return None;
    }

    if !subgraphs.is_empty() {
        Some(layout_with_subgraphs(
            &nodes, &node_map, &subgraphs, &sg_map, &edges, dir, kind,
        ))
    } else {
        Some(layout_flat_dag(&nodes, &node_map, &edges, dir, kind))
    }
}

fn layout_with_subgraphs(
    nodes: &[RawNode],
    node_map: &HashMap<String, usize>,
    subgraphs: &[RawSubgraph],
    sg_map: &HashMap<String, usize>,
    edges: &[RawEdge],
    dir: FlowDir,
    kind: MermaidDiagramKind,
) -> MermaidLayout {
    let mut sg_boxes: Vec<MermaidSubgraphBox> = Vec::with_capacity(subgraphs.len());
    let mut node_boxes: Vec<MermaidNodeBox> = Vec::with_capacity(nodes.len());
    let mut local_node_pos: HashMap<String, (f32, f32, f32, f32)> = HashMap::new();

    let node_max_cols = 24usize;
    let node_gap_x = 18.0f32;
    let node_gap_y = 14.0f32;
    let sg_pad_x = 18.0f32;
    let sg_header_h = 30.0f32;
    let sg_pad_b = 16.0f32;
    let sg_gap = 38.0f32;

    // 1. Lay out contents inside each subgraph independently around (0, 0)
    let mut sg_internal_dims: Vec<(f32, f32, Vec<MermaidNodeBox>)> =
        Vec::with_capacity(subgraphs.len());
    for sg in subgraphs {
        let mut inner_boxes = Vec::with_capacity(sg.nodes.len());
        let mut measured = Vec::with_capacity(sg.nodes.len());
        for nid in &sg.nodes {
            if let Some(&n_idx) = node_map.get(nid) {
                let rn = &nodes[n_idx];
                let (lines, nw, nh) = measure_node(&rn.label, rn.shape, node_max_cols);
                measured.push((rn, lines, nw, nh));
            }
        }

        let per_row = if dir.is_horizontal() { 1 } else { 3 };
        let mut cur_y = sg_header_h + 10.0;
        let mut max_row_w = estimate_text_px(&sg.title) + 32.0;
        for chunk in measured.chunks(per_row) {
            let row_w: f32 = chunk.iter().map(|c| c.2).sum::<f32>()
                + node_gap_x * (chunk.len().saturating_sub(1) as f32);
            let row_h = chunk.iter().map(|c| c.3).fold(40.0f32, f32::max);
            max_row_w = max_row_w.max(row_w);
            let mut cur_x = sg_pad_x;
            for &(rn, ref lines, nw, nh) in chunk {
                let ny = cur_y + (row_h - nh) * 0.5;
                inner_boxes.push(MermaidNodeBox {
                    id: rn.id.clone(),
                    label_lines: lines.clone(),
                    shape: rn.shape,
                    x: cur_x,
                    y: ny,
                    w: nw,
                    h: nh,
                    accent_idx: rn.accent_idx,
                });
                cur_x += nw + node_gap_x;
            }
            cur_y += row_h + node_gap_y;
        }
        let sg_w = (max_row_w + sg_pad_x * 2.0).max(200.0);
        let sg_h = (cur_y - node_gap_y + sg_pad_b).max(70.0);
        // Center rows horizontally within `sg_w`
        if !dir.is_horizontal() {
            for chunk in inner_boxes.chunks_mut(per_row) {
                let last_r = chunk.last().map_or(0.0, |b| b.x + b.w);
                let first_x = chunk.first().map_or(0.0, |b| b.x);
                let row_span = last_r - first_x;
                let shift = ((sg_w - row_span) * 0.5 - first_x).max(0.0);
                for b in chunk {
                    b.x += shift;
                }
            }
        }
        sg_internal_dims.push((sg_w, sg_h, inner_boxes));
    }

    // Also include any standalone nodes not inside a subgraph as virtual group entries
    let mut group_order: Vec<bool> = Vec::with_capacity(subgraphs.len()); // true = subgraph
    let mut group_id_to_idx: HashMap<String, usize> = HashMap::new();
    let mut group_dims: Vec<(f32, f32)> = Vec::new();
    let mut standalone_boxes: Vec<MermaidNodeBox> = Vec::new();

    for (si, sg) in subgraphs.iter().enumerate() {
        let g_idx = group_order.len();
        group_order.push(true);
        group_id_to_idx.insert(sg.id.clone(), g_idx);
        group_dims.push((sg_internal_dims[si].0, sg_internal_dims[si].1));
    }
    let mut standalone_idx_map: HashMap<usize, usize> = HashMap::new();
    for rn in nodes.iter().filter(|n| n.subgraph.is_none()) {
        let g_idx = group_order.len();
        let (lines, nw, nh) = measure_node(&rn.label, rn.shape, node_max_cols);
        let s_idx = standalone_boxes.len();
        standalone_boxes.push(MermaidNodeBox {
            id: rn.id.clone(),
            label_lines: lines,
            shape: rn.shape,
            x: 0.0,
            y: 0.0,
            w: nw,
            h: nh,
            accent_idx: rn.accent_idx,
        });
        group_order.push(false);
        group_id_to_idx.insert(rn.id.clone(), g_idx);
        group_dims.push((nw, nh));
        standalone_idx_map.insert(g_idx, s_idx);
    }

    // 2. Stack groups cleanly along primary axis in declaration order (with side-gutter for cross edges)
    let left_gutter = 24.0f32;
    let right_gutter = 28.0f32;
    let top_pad = 16.0f32;
    let max_cross = group_dims
        .iter()
        .map(|d| if dir.is_horizontal() { d.1 } else { d.0 })
        .fold(200.0f32, f32::max);

    let mut cur_primary = if dir.is_horizontal() {
        left_gutter
    } else {
        top_pad
    };
    let mut sg_rect_map: HashMap<String, (f32, f32, f32, f32)> = HashMap::new();

    for (g_idx, &is_sg) in group_order.iter().enumerate() {
        let (gw, gh) = group_dims[g_idx];
        let (gx, gy) = if dir.is_horizontal() {
            (cur_primary, top_pad + (max_cross - gh) * 0.5)
        } else {
            (left_gutter + (max_cross - gw) * 0.5, cur_primary)
        };

        if is_sg {
            let sg = &subgraphs[g_idx];
            sg_boxes.push(MermaidSubgraphBox {
                id: sg.id.clone(),
                title: sg.title.clone(),
                x: gx,
                y: gy,
                w: gw,
                h: gh,
                accent_idx: sg.accent_idx,
            });
            sg_rect_map.insert(sg.id.clone(), (gx, gy, gw, gh));
            for mut nb in sg_internal_dims[g_idx].2.clone() {
                nb.x += gx;
                nb.y += gy;
                local_node_pos.insert(nb.id.clone(), (nb.x, nb.y, nb.w, nb.h));
                node_boxes.push(nb);
            }
        } else if let Some(&s_idx) = standalone_idx_map.get(&g_idx) {
            let mut nb = standalone_boxes[s_idx].clone();
            nb.x = gx;
            nb.y = gy;
            local_node_pos.insert(nb.id.clone(), (nb.x, nb.y, nb.w, nb.h));
            node_boxes.push(nb);
        }

        cur_primary += if dir.is_horizontal() { gw } else { gh } + sg_gap;
    }

    let canvas_w = if dir.is_horizontal() {
        cur_primary - sg_gap + right_gutter
    } else {
        left_gutter + max_cross + right_gutter
    };
    let canvas_h = if dir.is_horizontal() {
        top_pad + max_cross + 20.0
    } else {
        cur_primary - sg_gap + 20.0
    };

    // 3. Route edges between node/subgraph bounding boxes
    let mut edge_paths = Vec::with_capacity(edges.len());
    let mut side_lane = 0usize;
    let lookup_rect = |id: &str| -> Option<(f32, f32, f32, f32)> {
        local_node_pos
            .get(id)
            .copied()
            .or_else(|| sg_rect_map.get(id).copied())
    };
    let lookup_group = |id: &str| -> Option<usize> {
        if let Some(&g) = group_id_to_idx.get(id) {
            return Some(g);
        }
        if let Some(&ni) = node_map.get(id)
            && let Some(sg) = nodes[ni].subgraph
        {
            return Some(sg);
        }
        let _ = sg_map;
        None
    };

    for e in edges {
        let (Some(fr), Some(tr)) = (lookup_rect(&e.from), lookup_rect(&e.to)) else {
            continue;
        };
        let fg = lookup_group(&e.from).unwrap_or(0);
        let tg = lookup_group(&e.to).unwrap_or(0);
        let (points, label_pos) = if fg == tg || (fg as isize - tg as isize).abs() == 1 {
            route_orthogonal_edge(fr, tr, dir.is_horizontal(), 0.0)
        } else {
            // Skip-layer edge: route gently along right/bottom outer lane so it never crosses text
            let lane_off = 10.0 + ((side_lane % 4) as f32) * 5.0;
            side_lane += 1;
            if dir.is_horizontal() {
                let x1 = fr.0 + fr.2 * 0.5;
                let y1 = fr.1 + fr.3;
                let x2 = tr.0 + tr.2 * 0.5;
                let y2 = tr.1 + tr.3;
                let lane_y = canvas_h - 6.0 - lane_off * 0.5;
                (
                    vec![(x1, y1), (x1, lane_y), (x2, lane_y), (x2, y2)],
                    ((x1 + x2) * 0.5, lane_y - 10.0),
                )
            } else {
                let x1 = fr.0 + fr.2;
                let y1 = fr.1 + fr.3 * 0.5;
                let x2 = tr.0 + tr.2;
                let y2 = tr.1 + tr.3 * 0.5;
                let lane_x = canvas_w - right_gutter + lane_off;
                (
                    vec![(x1, y1), (lane_x, y1), (lane_x, y2), (x2, y2)],
                    (lane_x, (y1 + y2) * 0.5),
                )
            }
        };
        edge_paths.push(MermaidEdgePath {
            points,
            label: e.label.clone(),
            label_pos,
            style: e.style,
            arrow_end: e.arrow_end,
            arrow_start: e.arrow_start,
        });
    }

    MermaidLayout {
        kind,
        width: canvas_w.max(240.0),
        height: canvas_h.max(100.0),
        subgraphs: sg_boxes,
        nodes: node_boxes,
        edges: edge_paths,
        lifelines: Vec::new(),
    }
}

fn layout_flat_dag(
    nodes: &[RawNode],
    node_map: &HashMap<String, usize>,
    edges: &[RawEdge],
    dir: FlowDir,
    kind: MermaidDiagramKind,
) -> MermaidLayout {
    let n = nodes.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indeg = vec![0usize; n];
    for e in edges {
        if let (Some(&u), Some(&v)) = (node_map.get(&e.from), node_map.get(&e.to))
            && u != v
        {
            adj[u].push(v);
            preds[v].push(u);
            indeg[v] += 1;
        }
    }

    // Cycle-safe longest-path layering
    let mut rank = vec![0usize; n];
    let mut visited = vec![false; n];
    let mut queue: Vec<usize> = (0..n).filter(|&i| indeg[i] == 0).collect();
    let mut head = 0usize;
    while head < queue.len() {
        let u = queue[head];
        head += 1;
        visited[u] = true;
        for &v in &adj[u] {
            if rank[v] < rank[u] + 1 {
                rank[v] = rank[u] + 1;
            }
            indeg[v] = indeg[v].saturating_sub(1);
            if indeg[v] == 0 {
                queue.push(v);
            }
        }
    }
    // Any remaining cyclic nodes keep a bounded rank derived from predecessors
    for i in 0..n {
        if !visited[i] {
            rank[i] = preds[i]
                .iter()
                .filter(|&&p| visited[p])
                .map(|&p| rank[p] + 1)
                .max()
                .unwrap_or(0);
        }
    }

    let max_rank = rank.iter().copied().max().unwrap_or(0);
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); max_rank + 1];
    for (i, &r) in rank.iter().enumerate() {
        layers[r].push(i);
    }

    // Simple barycenter ordering within each layer to reduce edge crossings
    let mut order_in_layer: Vec<f32> = vec![0.0; n];
    for l in &layers {
        for (pos, &u) in l.iter().enumerate() {
            order_in_layer[u] = pos as f32;
        }
    }
    for layer in layers.iter_mut().take(max_rank + 1).skip(1) {
        layer.sort_by(|&a, &b| {
            let ba = barycenter(&preds[a], &order_in_layer);
            let bb = barycenter(&preds[b], &order_in_layer);
            ba.partial_cmp(&bb).unwrap_or(std::cmp::Ordering::Equal)
        });
        for (pos, &u) in layer.iter().enumerate() {
            order_in_layer[u] = pos as f32;
        }
    }

    let max_cols = if dir.is_horizontal() { 22 } else { 24 };
    let measured: Vec<(Vec<String>, f32, f32)> = nodes
        .iter()
        .map(|rn| measure_node(&rn.label, rn.shape, max_cols))
        .collect();

    let layer_gap = if dir.is_horizontal() { 54.0 } else { 42.0 };
    let sibling_gap = if dir.is_horizontal() { 18.0 } else { 26.0 };
    let pad = 16.0f32;

    let layer_cross_sizes: Vec<f32> = layers
        .iter()
        .map(|l| {
            let sum: f32 = l
                .iter()
                .map(|&u| {
                    if dir.is_horizontal() {
                        measured[u].2
                    } else {
                        measured[u].1
                    }
                })
                .sum();
            sum + sibling_gap * (l.len().saturating_sub(1) as f32)
        })
        .collect();
    let max_cross = layer_cross_sizes.iter().copied().fold(80.0f32, f32::max);

    let mut boxes: Vec<Option<MermaidNodeBox>> = vec![None; n];
    let mut cur_primary = pad;

    for (r, l) in layers.iter().enumerate() {
        let layer_primary_size = l
            .iter()
            .map(|&u| {
                if dir.is_horizontal() {
                    measured[u].1
                } else {
                    measured[u].2
                }
            })
            .fold(40.0f32, f32::max);
        let cross_size = layer_cross_sizes[r];
        let mut cur_cross = pad + (max_cross - cross_size) * 0.5;

        for &u in l {
            let (ref lines, nw, nh) = measured[u];
            let (x, y) = if dir.is_horizontal() {
                (cur_primary + (layer_primary_size - nw) * 0.5, cur_cross)
            } else {
                (cur_cross, cur_primary + (layer_primary_size - nh) * 0.5)
            };
            boxes[u] = Some(MermaidNodeBox {
                id: nodes[u].id.clone(),
                label_lines: lines.clone(),
                shape: nodes[u].shape,
                x,
                y,
                w: nw,
                h: nh,
                accent_idx: nodes[u].accent_idx,
            });
            cur_cross += if dir.is_horizontal() { nh } else { nw } + sibling_gap;
        }
        cur_primary += layer_primary_size + layer_gap;
    }

    let canvas_w = if dir.is_horizontal() {
        cur_primary - layer_gap + pad
    } else {
        max_cross + pad * 2.0
    };
    let canvas_h = if dir.is_horizontal() {
        max_cross + pad * 2.0
    } else {
        cur_primary - layer_gap + pad
    };

    let mut node_boxes: Vec<MermaidNodeBox> = boxes.into_iter().flatten().collect();
    if dir == FlowDir::RL {
        for b in &mut node_boxes {
            b.x = canvas_w - b.x - b.w;
        }
    } else if dir == FlowDir::BT {
        for b in &mut node_boxes {
            b.y = canvas_h - b.y - b.h;
        }
    }

    let rect_map: HashMap<String, (f32, f32, f32, f32)> = node_boxes
        .iter()
        .map(|b| (b.id.clone(), (b.x, b.y, b.w, b.h)))
        .collect();

    let mut edge_paths = Vec::with_capacity(edges.len());
    for e in edges {
        let (Some(&fr), Some(&tr)) = (rect_map.get(&e.from), rect_map.get(&e.to)) else {
            continue;
        };
        let (points, label_pos) = route_orthogonal_edge(fr, tr, dir.is_horizontal(), 0.0);
        edge_paths.push(MermaidEdgePath {
            points,
            label: e.label.clone(),
            label_pos,
            style: e.style,
            arrow_end: e.arrow_end,
            arrow_start: e.arrow_start,
        });
    }

    MermaidLayout {
        kind,
        width: canvas_w.max(180.0),
        height: canvas_h.max(80.0),
        subgraphs: Vec::new(),
        nodes: node_boxes,
        edges: edge_paths,
        lifelines: Vec::new(),
    }
}

fn layout_sequence(body: &[&str]) -> Option<MermaidLayout> {
    let mut participants: Vec<(String, String)> = Vec::new(); // (id, label)
    let mut p_map: HashMap<String, usize> = HashMap::new();
    let mut messages: Vec<(usize, usize, MermaidEdgeStyle, String)> = Vec::new();

    let ensure_part = |id: &str,
                       label_opt: Option<&str>,
                       parts: &mut Vec<(String, String)>,
                       map: &mut HashMap<String, usize>|
     -> usize {
        if let Some(&idx) = map.get(id) {
            if let Some(lbl) = label_opt {
                parts[idx].1 = lbl.to_string();
            }
            idx
        } else {
            let idx = parts.len();
            let lbl = label_opt.unwrap_or(id).to_string();
            parts.push((id.to_string(), lbl));
            map.insert(id.to_string(), idx);
            idx
        }
    };

    for &line in body {
        let t = line.trim();
        let lower = t.to_ascii_lowercase();
        if lower.starts_with("participant ") || lower.starts_with("actor ") {
            let rest = t
                .split_once(' ')
                .map_or("", |(_, r)| r)
                .trim();
            if let Some((id_part, lbl_part)) = rest.split_once(" as ") {
                let id = id_part.trim();
                let lbl = strip_quotes(lbl_part.trim());
                ensure_part(id, Some(&lbl), &mut participants, &mut p_map);
            } else {
                let lbl = strip_quotes(rest);
                ensure_part(rest, Some(&lbl), &mut participants, &mut p_map);
            }
            continue;
        }
        if lower.starts_with("note ")
            || lower.starts_with("activate ")
            || lower.starts_with("deactivate ")
            || lower.starts_with("alt ")
            || lower.starts_with("else")
            || lower.starts_with("opt ")
            || lower.starts_with("loop ")
            || lower == "end"
            || lower.starts_with("autonumber")
        {
            continue;
        }

        const SEQ_ARROWS: &[(&str, MermaidEdgeStyle)] = &[
            ("-->>", MermaidEdgeStyle::Dashed),
            ("->>", MermaidEdgeStyle::Solid),
            ("-->)", MermaidEdgeStyle::Dashed),
            ("--)", MermaidEdgeStyle::Dashed),
            ("-)", MermaidEdgeStyle::Solid),
            ("--x", MermaidEdgeStyle::Dashed),
            ("-x", MermaidEdgeStyle::Solid),
            ("-->", MermaidEdgeStyle::Dashed),
            ("->", MermaidEdgeStyle::Solid),
        ];

        let (msg_part, text_part) = match t.split_once(':') {
            Some((a, b)) => (a.trim(), b.trim()),
            None => (t, ""),
        };
        let mut found = None;
        for &(arrow, style) in SEQ_ARROWS {
            if let Some((lhs, rhs)) = msg_part.split_once(arrow) {
                found = Some((lhs.trim(), rhs.trim(), style));
                break;
            }
        }
        if let Some((from_id, to_id, style)) = found
            && !from_id.is_empty()
            && !to_id.is_empty()
        {
            let f_idx = ensure_part(from_id, None, &mut participants, &mut p_map);
            let t_idx = ensure_part(to_id, None, &mut participants, &mut p_map);
            messages.push((f_idx, t_idx, style, text_part.to_string()));
        }
    }

    if participants.is_empty() {
        return None;
    }

    let measured_p: Vec<(Vec<String>, f32, f32)> = participants
        .iter()
        .map(|(_, lbl)| measure_node(lbl, MermaidNodeShape::Rounded, 18))
        .collect();
    let box_h = measured_p.iter().map(|m| m.2).fold(38.0f32, f32::max);
    let col_gap = 34.0f32;
    let pad_x = 20.0f32;
    let top_y = 14.0f32;
    let row_step = 48.0f32;

    let mut centers_x = Vec::with_capacity(participants.len());
    let mut cur_x = pad_x;
    for (i, (_, nw, _)) in measured_p.iter().enumerate() {
        let bw = nw.clamp(112.0, 188.0);
        let cx = cur_x + bw * 0.5;
        if let Some(&prev_cx) = centers_x.last() {
            let min_cx = prev_cx + 180.0;
            let final_cx = cx.max(min_cx);
            centers_x.push(final_cx);
            cur_x = final_cx + bw * 0.5 + col_gap;
        } else {
            centers_x.push(cx);
            cur_x += bw + col_gap;
        }
        let _ = i;
    }

    let msg_start_y = top_y + box_h + 34.0;
    let msg_area_h = (messages.len() as f32) * row_step;
    let bot_y = msg_start_y + msg_area_h + 16.0;
    let canvas_w = cur_x - col_gap + pad_x;
    let canvas_h = bot_y + box_h + 16.0;

    let mut nodes = Vec::with_capacity(participants.len() * 2);
    let mut lifelines = Vec::with_capacity(participants.len());

    for (i, ((id, _), (lines, nw, _))) in participants.iter().zip(measured_p.iter()).enumerate() {
        let bw = nw.clamp(112.0, 188.0);
        let cx = centers_x[i];
        nodes.push(MermaidNodeBox {
            id: id.clone(),
            label_lines: lines.clone(),
            shape: MermaidNodeShape::Rounded,
            x: cx - bw * 0.5,
            y: top_y,
            w: bw,
            h: box_h,
            accent_idx: i % 6,
        });
        nodes.push(MermaidNodeBox {
            id: format!("{id}_foot"),
            label_lines: lines.clone(),
            shape: MermaidNodeShape::Rounded,
            x: cx - bw * 0.5,
            y: bot_y,
            w: bw,
            h: box_h,
            accent_idx: i % 6,
        });
        lifelines.push(MermaidLifeline {
            x: cx,
            y_start: top_y + box_h,
            y_end: bot_y,
        });
    }

    let mut edges = Vec::with_capacity(messages.len());
    for (mi, (f_idx, t_idx, style, text)) in messages.into_iter().enumerate() {
        let y = msg_start_y + (mi as f32) * row_step;
        let x1 = centers_x[f_idx];
        let x2 = centers_x[t_idx];
        if f_idx == t_idx {
            let loop_w = 34.0;
            let loop_h = 22.0;
            edges.push(MermaidEdgePath {
                points: vec![(x1, y), (x1 + loop_w, y), (x1 + loop_w, y + loop_h), (x1, y + loop_h)],
                label: (!text.is_empty()).then_some(text),
                label_pos: (x1 + loop_w + 16.0, y + 6.0),
                style,
                arrow_end: true,
                arrow_start: false,
            });
        } else {
            edges.push(MermaidEdgePath {
                points: vec![(x1, y), (x2, y)],
                label: (!text.is_empty()).then_some(text),
                label_pos: ((x1 + x2) * 0.5, y - 14.0),
                style,
                arrow_end: true,
                arrow_start: false,
            });
        }
    }

    Some(MermaidLayout {
        kind: MermaidDiagramKind::Sequence,
        width: canvas_w.max(240.0),
        height: canvas_h.max(120.0),
        subgraphs: Vec::new(),
        nodes,
        edges,
        lifelines,
    })
}

fn route_orthogonal_edge(
    fr: (f32, f32, f32, f32),
    tr: (f32, f32, f32, f32),
    horizontal: bool,
    mid_bias: f32,
) -> (Vec<(f32, f32)>, (f32, f32)) {
    if horizontal {
        let (x1, y1, x2, y2) = if fr.0 + fr.2 <= tr.0 + 4.0 {
            (fr.0 + fr.2, fr.1 + fr.3 * 0.5, tr.0, tr.1 + tr.3 * 0.5)
        } else if tr.0 + tr.2 <= fr.0 + 4.0 {
            (fr.0, fr.1 + fr.3 * 0.5, tr.0 + tr.2, tr.1 + tr.3 * 0.5)
        } else {
            (fr.0 + fr.2 * 0.5, fr.1 + fr.3, tr.0 + tr.2 * 0.5, tr.1)
        };
        if (y1 - y2).abs() < 2.0 {
            (vec![(x1, y1), (x2, y2)], ((x1 + x2) * 0.5, y1 - 12.0))
        } else {
            let xm = (x1 + x2) * 0.5 + mid_bias;
            (
                vec![(x1, y1), (xm, y1), (xm, y2), (x2, y2)],
                (xm, (y1 + y2) * 0.5 - 10.0),
            )
        }
    } else {
        let (x1, y1, x2, y2) = if fr.1 + fr.3 <= tr.1 + 4.0 {
            (fr.0 + fr.2 * 0.5, fr.1 + fr.3, tr.0 + tr.2 * 0.5, tr.1)
        } else if tr.1 + tr.3 <= fr.1 + 4.0 {
            (fr.0 + fr.2 * 0.5, fr.1, tr.0 + tr.2 * 0.5, tr.1 + tr.3)
        } else {
            (fr.0 + fr.2, fr.1 + fr.3 * 0.5, tr.0, tr.1 + tr.3 * 0.5)
        };
        if (x1 - x2).abs() < 2.0 {
            (vec![(x1, y1), (x2, y2)], (x1 + 12.0, (y1 + y2) * 0.5))
        } else {
            let ym = (y1 + y2) * 0.5 + mid_bias;
            (
                vec![(x1, y1), (x1, ym), (x2, ym), (x2, y2)],
                ((x1 + x2) * 0.5, ym - 10.0),
            )
        }
    }
}

fn barycenter(preds: &[usize], order: &[f32]) -> f32 {
    if preds.is_empty() {
        return 0.0;
    }
    let sum: f32 = preds.iter().map(|&p| order[p]).sum();
    sum / (preds.len() as f32)
}

fn parse_subgraph_header(rest: &str) -> (String, String) {
    if let Some(pos) = rest.find('[')
        && let Some(end) = rest.rfind(']')
        && end > pos
    {
        let id = rest[..pos].trim().to_string();
        let title = strip_quotes(rest[pos + 1..end].trim());
        return (id, title);
    }
    let stripped = strip_quotes(rest);
    let id = rest
        .split_whitespace()
        .next()
        .unwrap_or(rest)
        .trim_matches('"')
        .to_string();
    (id, stripped)
}

type EdgeSpec = (MermaidEdgeStyle, bool, bool, Option<String>);

fn split_edge_chain(line: &str) -> Vec<(&str, Option<EdgeSpec>)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut seg_start = 0usize;
    let mut in_quote = false;
    let mut bracket_depth = 0i32;
    let mut pending_edge: Option<EdgeSpec> = None;

    const PATTERNS: &[(&[u8], MermaidEdgeStyle, bool, bool)] = &[
        (b"<-->", MermaidEdgeStyle::Solid, true, true),
        (b"-.->", MermaidEdgeStyle::Dashed, false, true),
        (b"==>", MermaidEdgeStyle::Thick, false, true),
        (b"-->", MermaidEdgeStyle::Solid, false, true),
        (b"---", MermaidEdgeStyle::Solid, false, false),
        (b"-.-", MermaidEdgeStyle::Dashed, false, false),
        (b"===", MermaidEdgeStyle::Thick, false, false),
        (b"->", MermaidEdgeStyle::Solid, false, true),
    ];

    while i < len {
        let b = bytes[i];
        if b == b'"' {
            in_quote = !in_quote;
            i += 1;
            continue;
        }
        if !in_quote {
            match b {
                b'[' | b'(' | b'{' => {
                    bracket_depth += 1;
                    i += 1;
                    continue;
                }
                b']' | b')' | b'}' => {
                    bracket_depth = (bracket_depth - 1).max(0);
                    i += 1;
                    continue;
                }
                _ => {}
            }
            if bracket_depth == 0
                && let Some(&(pat, style, a_s, a_e)) = PATTERNS
                    .iter()
                    .find(|(p, _, _, _)| i + p.len() <= len && &bytes[i..i + p.len()] == *p)
            {
                let node_tok = line[seg_start..i].trim();
                if !node_tok.is_empty() {
                    out.push((node_tok, pending_edge.take()));
                }
                let mut after = i + pat.len();
                let mut lbl = None;
                let after_ws = line[after..].trim_start();
                after = len - after_ws.len();
                if let Some(rest) = after_ws.strip_prefix('|')
                    && let Some(pipe_end) = rest.find('|')
                {
                    let l = rest[..pipe_end].trim();
                    if !l.is_empty() {
                        lbl = Some(l.to_string());
                    }
                    after += 1 + pipe_end + 1;
                }
                pending_edge = Some((style, a_s, a_e, lbl));
                seg_start = after;
                i = after;
                continue;
            }
        }
        i += 1;
    }

    let tail = line[seg_start..].trim();
    if !tail.is_empty() {
        out.push((tail, pending_edge));
    }
    out
}

fn parse_node_token(raw: &str) -> (String, Option<String>, Option<MermaidNodeShape>) {
    let t = raw.trim();
    if t.is_empty() {
        return (String::new(), None, None);
    }
    // Find first shape opener
    let open_pos = t.find(['[', '(', '{']);
    let Some(pos) = open_pos else {
        return (t.to_string(), None, None);
    };
    let id = t[..pos].trim().to_string();
    let rest = &t[pos..];

    let (shape, inner) = if let Some(s) = rest.strip_prefix("([").and_then(|r| r.strip_suffix("])")) {
        (MermaidNodeShape::Stadium, s)
    } else if let Some(s) = rest.strip_prefix("((").and_then(|r| r.strip_suffix("))")) {
        (MermaidNodeShape::Circle, s)
    } else if let Some(s) = rest.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        (MermaidNodeShape::Rect, s)
    } else if let Some(s) = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')) {
        (MermaidNodeShape::Rounded, s)
    } else if let Some(s) = rest.strip_prefix('{').and_then(|r| r.strip_suffix('}')) {
        (MermaidNodeShape::Diamond, s)
    } else {
        return (id, None, None);
    };

    let clean = strip_quotes(inner.trim());
    (id, Some(clean), Some(shape))
}

fn strip_quotes(s: &str) -> String {
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

fn measure_node(label: &str, shape: MermaidNodeShape, max_cols: usize) -> (Vec<String>, f32, f32) {
    let lines = wrap_mermaid_label(label, max_cols);
    let max_px = lines
        .iter()
        .map(|l| estimate_text_px(l))
        .fold(32.0f32, f32::max);
    let pad_x = match shape {
        MermaidNodeShape::Diamond => 32.0,
        MermaidNodeShape::Stadium | MermaidNodeShape::Circle => 24.0,
        _ => 22.0,
    };
    let w = (max_px + pad_x).clamp(64.0, 250.0);
    let h = ((lines.len() as f32) * 18.0 + 18.0).max(36.0);
    (lines, w, h)
}

fn wrap_mermaid_label(label: &str, max_cols: usize) -> Vec<String> {
    let norm = label
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("<BR/>", "\n")
        .replace("<BR>", "\n");
    let mut out = Vec::new();
    for part in norm.split('\n') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut cur = String::new();
        let mut cols = 0usize;
        for word in trimmed.split_inclusive([' ', '/', ',']) {
            let ww = word
                .chars()
                .map(|c| UnicodeWidthChar::width(c).unwrap_or(1).max(1))
                .sum::<usize>();
            if cols > 0 && cols + ww > max_cols {
                out.push(cur.trim_end().to_string());
                cur.clear();
                cols = 0;
            }
            if ww > max_cols {
                for ch in word.chars() {
                    let cw = UnicodeWidthChar::width(ch).unwrap_or(1).max(1);
                    if cols > 0 && cols + cw > max_cols {
                        out.push(cur.trim_end().to_string());
                        cur.clear();
                        cols = 0;
                    }
                    cur.push(ch);
                    cols += cw;
                }
            } else {
                cur.push_str(word);
                cols += ww;
            }
        }
        if !cur.trim().is_empty() {
            out.push(cur.trim().to_string());
        }
    }
    if out.is_empty() {
        out.push(label.to_string());
    }
    out
}

fn estimate_text_px(s: &str) -> f32 {
    let cols: f32 = s
        .chars()
        .map(|c| {
            let w = UnicodeWidthChar::width(c).unwrap_or(1) as f32;
            if w >= 2.0 { 13.5 } else { 7.6 }
        })
        .sum();
    cols
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_plan_md_mermaid_diagrams_and_rejects_unsupported() {
        // 1. Flowchart TD with 6 subgraphs and subgraph-to-subgraph edges (PLAN.md 2.2)
        let plan_arch = r#"
flowchart TD
    subgraph Platform["平台宿主与渲染底座 (Platform & GPU Base)"]
        Winit["窗口与原生输入事件 (winit / Wayland / X11 / macOS / Win32)"]
        WGPU["极简 GPU 渲染引擎 (wgpu + PipelineCache + 动态字形图集)"]
        Shaper["混合文本塑形引擎 (等宽 ASCII 快速路径 + cosmic-text / swash)"]
    end
    subgraph UI["自研轻量 GPU UI 层 (Zero-DOM UI Framework)"]
        Layout["弹性与块级布局引擎 (taffy + 虚拟滚动视口裁剪)"]
        Widgets["工作区组件 (分屏网格 / 标签栏 / 文件树 / 命令面板 / 浮动工具栏)"]
    end
    subgraph Projection["统一视图投影管线 (Composable DisplayMap)"]
        Viewport["视口场景构建器 (仅计算可视行 ± 预留缓冲)"]
        WrapTab["软换行与制表符层 (WrapMap & TabMap)"]
    end
    subgraph Core["无头文档与协同内核 (Headless Editor Core)"]
        Buffer["持久化不可变文本内核 (SumTree Rope + O(1) 快照 + 逻辑 Anchor)"]
    end
    Winit --> UI
    UI --> WGPU
    Projection --> Shaper
    Shaper --> WGPU
    Projection --> Core
"#;
        let l1 = parse_and_layout_mermaid(plan_arch).expect("plan arch flowchart");
        assert_eq!(l1.kind, MermaidDiagramKind::Flowchart);
        assert_eq!(l1.subgraphs.len(), 4);
        assert!(l1.nodes.len() >= 8);
        assert_eq!(l1.edges.len(), 5);
        assert!(l1.width > 300.0 && l1.height > 300.0);

        // 2. Flowchart LR linear chain (PLAN.md module 4)
        let lr_chain = r#"
flowchart LR
    A["BufferSnapshot (原始 UTF-8 Rope)"] --> B["InlayMap (LSP 内联提示 / AI 幽灵文本)"]
    B --> C["Fold & SyntaxHideMap (代码折叠 / Markdown 语法标记隐藏)"]
    C --> D["BlockMap (标题字号行高 / Callout 卡片 / 可视表格 / 图片占位)"]
    D --> E["Wrap & TabMap (代码等宽换行 / Markdown 比例字体自然段软换行)"]
    E --> F["ViewportScene (仅输出屏幕可见区域的 GPU 绘制图元)"]
"#;
        let l2 = parse_and_layout_mermaid(lr_chain).expect("lr chain");
        assert_eq!(l2.nodes.len(), 6);
        assert_eq!(l2.edges.len(), 5);
        assert!(l2.width > l2.height);

        // 3. Sequence diagram with 6 participants (PLAN.md 4.1)
        let seq = r#"
sequenceDiagram
    participant OS as "OS 输入事件 (120Hz+)"
    participant UI as "UI 主线程 (无锁)"
    participant Core as "OneTextRope + CRDT"
    participant DM as "DisplayMap 视口投影"
    participant GPU as "wgpu 批处理渲染"
    participant BG as "后台线程池 & 网络"
    OS->>UI: 按键 / IME 输入事件
    UI->>Core: 应用编辑事务 (< 20µs, O(log N))
    Core-->>UI: 生成新不可变 Snapshot
    Core--)BG: 异步派发 Snapshot
    UI->>DM: 增量更新可视行投影
    DM->>GPU: 生成 Instanced 图元缓冲
    GPU-->>OS: VSync 上屏显示
    BG--)UI: 增量语法树就绪
"#;
        let l3 = parse_and_layout_mermaid(seq).expect("sequence diagram");
        assert_eq!(l3.kind, MermaidDiagramKind::Sequence);
        assert_eq!(l3.lifelines.len(), 6);
        assert_eq!(l3.edges.len(), 8);

        // 4. Fork-join Flowchart LR (PLAN.md 4.2)
        let fork_join = r#"
flowchart LR
    T0["0ms: 进程入口"] --> P1["主线程: 解析参数 + 创建原生窗口 (winit)"]
    T0 --> P2["线程 A: 初始化 wgpu Device + 加载磁盘 PipelineCache"]
    T0 --> P3["线程 B: mmap 字体索引缓存 + 读取目标文件构建首屏 Rope"]
    P1 --> Sync["~20-35ms: Surface 与首屏 Snapshot 汇合"]
    P2 --> Sync
    P3 --> Sync
    Sync --> Paint["~30-45ms: 首屏 DisplayMap 塑形 + GPU 提交首帧 (可交互!)"]
    Paint --> Lazy["首帧之后异步执行: Tree-sitter 全量高亮 / Git 状态 / LSP 启动 / CRDT 联网"]
"#;
        let l4 = parse_and_layout_mermaid(fork_join).expect("fork join");
        assert_eq!(l4.nodes.len(), 7);
        assert_eq!(l4.edges.len(), 8);

        // 5. State diagram
        let st = "stateDiagram-v2\n[*] --> Idle\nIdle --> Running : start\nRunning --> [*]\n";
        let l5 = parse_and_layout_mermaid(st).expect("state diagram");
        assert_eq!(l5.kind, MermaidDiagramKind::State);
        assert!(l5.edges.len() == 3);

        // 6. Unsupported diagram falls back to None
        assert!(parse_and_layout_mermaid("pie title Pets\n\"Dogs\" : 386").is_none());
    }
}
