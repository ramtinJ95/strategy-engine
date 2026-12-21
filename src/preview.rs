//! Diagnostic plan view, not a second source of placement or routing logic.
use super::{
    DVec2, Snapshot,
    routes::{PATH_RADIUS, ROAD_RADIUS},
};
use std::fmt::Write;

fn stroke(svg: &mut String, points: &[DVec2], radius: f64, color: &str) {
    write!(
        svg,
        r#"<polyline fill="none" stroke="{color}" stroke-width="{}" points=""#,
        radius * 2.0
    )
    .unwrap();
    for p in points {
        write!(svg, "{},{} ", p.x, p.y).unwrap();
    }
    svg.push_str(r#""/>"#);
}

impl Snapshot<'_> {
    pub fn svg(&self) -> String {
        let mut min = DVec2::splat(f64::INFINITY);
        let mut max = -min;
        if let Some(field) = &self.world.relief {
            max = DVec2::splat(f64::from(field.plan.half()));
            min = -max;
        }
        for r in self.world.spans.values() {
            let b = r.extent();
            min = min.min(b.min);
            max = max.max(b.max);
        }
        for &p in self
            .roads()
            .flat_map(|road| road.iter())
            .chain(self.stair_link.iter().flatten())
            .chain(
                self.crossings
                    .values()
                    .flat_map(|c| c.ground.iter().chain(c.stairs.iter().flatten())),
            )
        {
            min = min.min(p);
            max = max.max(p);
        }
        for site in self.world.sites.values() {
            min = min.min(site.center - site.size * 0.5);
            max = max.max(site.center + site.size * 0.5);
        }
        if !min.is_finite() {
            min = DVec2::ZERO;
            max = DVec2::ZERO;
        }
        let margin = DVec2::splat(3.0);
        min -= margin;
        max += margin;
        let size = max - min;
        let mut svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="{}" viewBox="{} {} {} {}" stroke-linecap="round" stroke-linejoin="round"><rect x="{}" y="{}" width="100%" height="100%" fill="#a5b88b"/>"##,
            (1000.0 * size.y / size.x).round().clamp(1.0, 1500.0),
            min.x,
            min.y,
            size.x,
            size.y,
            min.x,
            min.y
        );
        if let Some(field) = &self.world.relief {
            // Trace the same facets as the renderer, at two-metre intervals.
            svg.push_str(r##"<path fill="none" stroke="#766847" stroke-width=".11" d=""##);
            let raised = field
                .fills
                .iter()
                .flat_map(|f| f.faces(field).map(|(tri, _)| tri));
            for [a, b, c] in field.grid.triangles(&field.fills).chain(raised) {
                let mut y = 2.;
                while y <= a.y.max(b.y).max(c.y) {
                    let mut op = 'M';
                    for (p, q) in [(a, b), (b, c), (c, a)] {
                        if (p.y < y) != (q.y < y) {
                            let v = p.lerp(q, (y - p.y) / (q.y - p.y));
                            write!(svg, "{op}{:.2},{:.2}", v.x, v.z).unwrap();
                            op = 'L';
                        }
                    }
                    y += 2.;
                }
            }
            svg.push_str(r#""/>"#);
        }
        // Paint ground approaches below the span rectangle. Otherwise a
        // road through the tunnel can overpaint the dashed passage and
        // upper link, making the two levels look like a junction.
        let paint_roads = |svg: &mut String, below: bool| {
            let lower = |r: &&crate::Road| {
                (!self.world.spans.is_empty() && r.level() == crate::terrain::GROUND) == below
            };
            for road in self.roads().filter(lower) {
                let radius = match road {
                    crate::Road::Native { native_width, .. } => native_width * 0.5,
                    _ => ROAD_RADIUS,
                };
                stroke(svg, road, radius, "#b08a5f");
            }
            for path in self.paths.values().flatten().filter(lower) {
                stroke(svg, path, PATH_RADIUS, "#ffe1a3");
            }
        };
        if !self.world.spans.is_empty() {
            for bank in self.world.spans.banks() {
                let size = bank.max - bank.min;
                write!(svg, r##"<rect x="{}" y="{}" width="{}" height="{}" fill="#829761" stroke="#675f52" stroke-width=".28"/>"##, bank.min.x, bank.min.z, size.x, size.z).unwrap();
            }
            paint_roads(&mut svg, true);
        }
        for (id, r) in self.world.spans.iter() {
            let b = r.bounds();
            let [w, h] = r.world_size();
            write!(svg, r##"<rect x="{}" y="{}" width="{w}" height="{h}" fill="#829761" stroke="#675f52" stroke-width=".28"/>"##, b.min.x, b.min.y).unwrap();
            let links = self.crossings[id.as_str()];
            svg.push_str(
                r#"<g stroke-linecap="butt" stroke-dasharray=".9 .35"><title>Tunnel</title>"#,
            );
            stroke(&mut svg, &links.ground, ROAD_RADIUS, "#534940");
            svg.push_str("</g>");
            stroke(&mut svg, &links.upper, ROAD_RADIUS + 0.2, "#f5e1b5");
            stroke(&mut svg, &links.upper, ROAD_RADIUS, "#b08a5f");
            for grade in links.grades() {
                stroke(&mut svg, &grade, ROAD_RADIUS, "#b08a5f");
            }
        }
        if let Some(t) = self.world.terrace {
            stroke(
                &mut svg,
                &[DVec2::new(min.x, t.edge_z), DVec2::new(max.x, t.edge_z)],
                0.12,
                "#625045",
            );
        }
        for t in self
            .world
            .terrace
            .into_iter()
            .map(crate::Terrace::flight)
            .chain(self.world.spans.values().filter_map(|s| s.flight()))
        {
            stroke(&mut svg, &t.landings(), ROAD_RADIUS, "#b08a5f");
            for step in t.treads() {
                stroke(
                    &mut svg,
                    &[
                        DVec2::new(step.min.x, step.max.z),
                        DVec2::new(step.max.x, step.max.z),
                    ],
                    0.09,
                    "#eee0c2",
                );
            }
        }
        paint_roads(&mut svg, false);
        for (id, site) in &self.world.sites {
            if let Some(tree) = &site.model.tree {
                let crown = crate::routes::projection(tree.crown);
                let trunk = crate::routes::projection(tree.trunk);
                let width = trunk.max - trunk.min;
                let span = crown.max - crown.min;
                write!(svg, r##"<g><title>{id}</title><rect x="{}" y="{}" width="{}" height="{}" fill="#386041" fill-opacity=".12" stroke="#386041" stroke-width=".08"/><rect x="{}" y="{}" width="{}" height="{}" fill="#5b382a"/></g>"##,
                    crown.min.x, crown.min.y, span.x, span.y, trunk.min.x, trunk.min.y, width.x, width.y).unwrap();
                continue;
            }
            let origin = site.center - site.size * 0.5;
            let fill = match (site.piece(), site.prop) {
                (Some(crate::Piece::Tower), _) => "#635947",
                (Some(crate::Piece::Opening), _) => "#ad693a",
                (Some(crate::Piece::Panel), _) => "#9a907a",
                (_, Some(crate::Prop::Boulder)) => "#827964",
                (_, Some(_)) => "#386041",
                (_, None) if site.door.is_some() => "#994d38",
                (_, None) => "#49656c",
            };
            write!(svg, r##"<rect x="{}" y="{}" width="{}" height="{}" fill="{fill}" stroke="#3b3631" stroke-width=".12"/>"##, origin.x, origin.y, site.size.x, site.size.y).unwrap();
            if let Some((door, _)) = site.entrance() {
                let fill = if site.disconnected {
                    "#879498"
                } else if self.paths[id.as_str()].is_some() {
                    "#fff6ce"
                } else {
                    "#e04226"
                };
                write!(svg, r##"<circle cx="{}" cy="{}" r=".3" fill="{fill}" stroke="#3b3631" stroke-width=".1"/>"##, door.x, door.y).unwrap();
            }
            // IDs are restricted to ASCII letters, digits, underscores and hyphens.
            let font = (site.size.x * 1.4 / id.len() as f64)
                .min(site.size.y * 0.6)
                .min(1.0);
            write!(svg, r#"<text x="{}" y="{}" font-family="sans-serif" font-size="{font}" text-anchor="middle" fill="white">{id}</text>"#, site.center.x, site.center.y + font * 0.35).unwrap();
        }
        svg.push_str("</svg>");
        svg
    }
}
