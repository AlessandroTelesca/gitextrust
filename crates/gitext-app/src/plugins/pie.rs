//! A pie chart drawn with the painter, with the text of a slice where the pointer is.

use egui::epaint::Mesh;
use egui::{Pos2, Rect, Sense, Shape, Stroke, Ui, vec2};
use gitext_i18n::tr;
use gitext_ui::theme::palette;

/// GE's `InitialAngle`, clockwise from three o'clock.
const START: f32 = -30.0;
/// The arc of one triangle, in degrees.
const STEP: f32 = 2.0;
/// Slices thinner than this get no outline: many of them would be all outline.
const OUTLINED: f32 = 1.5;

/// Where each slice starts and ends, in degrees from [`START`] on; empty without a value.
fn angles(values: &[u64]) -> Vec<(f32, f32)> {
    let total: u64 = values.iter().sum();
    if total == 0 {
        return Vec::new();
    }
    let at = |sum: u64| START + (sum as f64 / total as f64 * 360.0) as f32;
    let mut sum = 0;
    values
        .iter()
        .map(|value| {
            let from = at(sum);
            sum += value;
            (from, at(sum))
        })
        .collect()
}

/// The slice at `pointer`, if it is on the pie.
fn slice_at(slices: &[(f32, f32)], centre: Pos2, radius: f32, pointer: Pos2) -> Option<usize> {
    let from = pointer - centre;
    if from.length() > radius {
        return None;
    }
    let angle = (from.y.atan2(from.x).to_degrees() - START).rem_euclid(360.0) + START;
    slices.iter().position(|&(a, b)| angle >= a && angle < b)
}

/// The pie of `values` in what `ui` has left; `text(i)` names slice `i` under the pointer.
pub(super) fn pie(ui: &mut Ui, values: &[u64], text: impl Fn(usize) -> String) {
    let size = ui.available_size().max(vec2(40.0, 40.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, tr("Pie chart")));
    let rect = Rect::from_center_size(rect.center(), rect.size() - vec2(20.0, 20.0));
    let centre = rect.center();
    let radius = (rect.width().min(rect.height()) / 2.0).max(1.0);
    let p = palette();
    let outline = Stroke::new(1.0, p.text_muted);
    let on_arc = |degrees: f32| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        centre + radius * vec2(cos, sin)
    };
    let slices = angles(values);
    let mut outlines = Vec::new();
    for (i, &(from, to)) in slices.iter().enumerate() {
        if to <= from {
            continue;
        }
        let steps = ((to - from) / STEP).ceil().max(1.0) as u32;
        let arc: Vec<Pos2> = (0..=steps)
            .map(|step| on_arc(from + (to - from) * step as f32 / steps as f32))
            .collect();
        // Neighbours share their edges, so a mesh and no anti-aliased polygons.
        let colour = p.chart[i % p.chart.len()];
        let mut mesh = Mesh::default();
        mesh.colored_vertex(centre, colour);
        for &point in &arc {
            mesh.colored_vertex(point, colour);
        }
        for step in 0..steps {
            mesh.add_triangle(0, step + 1, step + 2);
        }
        ui.painter().add(mesh);
        // The two radii, each a line of its own: a path through the centre gets a spike there
        // as long as its corner is sharp. A whole circle has none.
        if to - from > OUTLINED && to - from < 359.99 {
            for end in [from, to] {
                outlines.push(Shape::line_segment([centre, on_arc(end)], outline));
            }
        }
    }
    ui.painter().extend(outlines);
    if !slices.is_empty() {
        ui.painter().circle_stroke(centre, radius, outline);
    }
    let hovered = response
        .hover_pos()
        .and_then(|at| slice_at(&slices, centre, radius, at));
    if let Some(slice) = hovered {
        response.on_hover_text_at_pointer(text(slice));
    }
}

#[cfg(test)]
mod tests {
    use egui::pos2;

    use super::*;

    #[test]
    fn slices_cover_the_circle_and_are_found_under_the_pointer() {
        assert!(angles(&[0, 0]).is_empty());
        let slices = angles(&[1, 0, 3]);
        assert_eq!(slices, [(-30.0, 60.0), (60.0, 60.0), (60.0, 330.0)]);
        let centre = pos2(10.0, 10.0);
        let at = |x, y| slice_at(&slices, centre, 5.0, pos2(x, y));
        // Three o'clock is in the first slice, nine o'clock in the last.
        assert_eq!(at(14.0, 10.0), Some(0));
        assert_eq!(at(6.0, 10.0), Some(2));
        // Twelve o'clock lies before the start of the first one.
        assert_eq!(at(10.0, 6.0), Some(2));
        assert_eq!(at(20.0, 10.0), None);
    }

    #[test]
    fn nothing_is_drawn_outside_the_pie() {
        // A whole circle, a sharp slice, one next to all of it, and one too thin to outline.
        for values in [&[5][..], &[1000, 6], &[6, 1000], &[1000, 1], &[1, 1]] {
            let ctx = egui::Context::default();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| pie(ui, values, |_| String::new()));
            out.textures_delta.clear();
            let (centre, radius) = out
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    Shape::Circle(circle) => Some((circle.center, circle.radius)),
                    _ => None,
                })
                .expect("the circle");
            for primitive in ctx.tessellate(out.shapes, out.pixels_per_point) {
                let egui::epaint::Primitive::Mesh(mesh) = primitive.primitive else {
                    continue;
                };
                for vertex in mesh.vertices {
                    let away = (vertex.pos - centre).length();
                    assert!(away <= radius + 3.0, "{values:?}: {away} of {radius}");
                }
            }
        }
    }
}
