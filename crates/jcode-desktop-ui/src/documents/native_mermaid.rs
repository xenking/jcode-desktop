//! Native GPUI painting for mmdr's backend-neutral vector scenes.
//!
//! The renderer outlines text and geometry. Tessellate once, then transform
//! vertices at paint time. Only bitmap-only font glyphs (such as color emoji)
//! use the shared image cache.
//!
//! GPUI has no isolated group or multiply blend primitive. Group opacity is
//! applied per path and multiply uses source-over. This only approximates
//! overlapping translucent groups (not geometry). Clips intersect tessellated
//! geometry directly. Unsupported nonhorizontal/multistop gradients return
//! errors, never bitmaps.
use std::sync::Arc;

use gpui::{
    AnyElement, Background, Bounds, ContentMask, Path, PathBuilder, Pixels, Point, Rgba, canvas,
    div, linear_color_stop, linear_gradient, point, prelude::*, px, size,
};
use lyon_tessellation::{
    BuffersBuilder, FillOptions, FillTessellator, VertexBuffers, geometry_builder::Positions, math,
    path::Path as LyonPath,
};
use mermaid_rs_renderer::scene::{
    BlendMode, Color, FillRule, Paint, PathCommand, Scene, SceneCommand,
};

pub(crate) const MAX_DIAGRAM_HEIGHT: f32 = 520.;

/// A cached, tessellated vector diagram. Cloning does not duplicate geometry.
#[derive(Clone)]
pub(crate) struct NativeMermaid {
    width: f32,
    height: f32,
    primitives: Arc<[Primitive]>,
}

enum Primitive {
    Path(NativePath),
    Glyph {
        image: Arc<gpui::Image>,
        bounds: Bounds<Pixels>,
        clip: Option<Bounds<Pixels>>,
    },
}

struct NativeClip {
    bounds: Bounds<Pixels>,
    mesh: Option<Vec<Triangle>>,
}

// Positive winding in scene coordinates keeps the clip interior on the same side of each edge.
type Triangle = [Point<Pixels>; 3];

struct NativePath {
    triangles: Vec<Triangle>,
    paint: Background,
    clip: Option<Bounds<Pixels>>,
}

impl NativePath {
    fn path_at(&self, transform: &Fit) -> Option<Path> {
        let mut builder =
            PathBuilder::fill().with_style(gpui::PathStyle::Fill(gpui::FillOptions {
                fill_rule: gpui::FillRule::NonZero,
            }));
        // One fill preserves primitive opacity and cancels shared triangle edges.
        for &[a, b, c] in &self.triangles {
            builder.move_to(transform.point(a));
            builder.line_to(transform.point(b));
            builder.line_to(transform.point(c));
            builder.close();
        }
        builder.build().ok()
    }
}

impl NativeMermaid {
    pub(crate) fn new(scene: &Scene) -> Result<Self, String> {
        if !scene.width.is_finite()
            || !scene.height.is_finite()
            || scene.width <= 0.
            || scene.height <= 0.
        {
            return Err("Mermaid scene has invalid dimensions".into());
        }
        let mut primitives = Vec::with_capacity(scene.commands.len());
        let mut clips: Vec<NativeClip> = Vec::new();
        let mut layers = vec![1f32];
        for command in &scene.commands {
            let (path, paint, fill_rule) = match command {
                SceneCommand::BitmapGlyph {
                    png,
                    x,
                    y,
                    width,
                    height,
                } => {
                    primitives.push(Primitive::Glyph {
                        image: crate::image_cache::encoded(
                            gpui::ImageFormat::Png,
                            png.as_ref().clone(),
                        ),
                        bounds: Bounds::new(point(px(*x), px(*y)), size(px(*width), px(*height))),
                        clip: clips.last().map(|clip| clip.bounds),
                    });
                    continue;
                }
                SceneCommand::FillPath {
                    path,
                    paint,
                    fill_rule,
                } => (path, paint, fill_rule),
                SceneCommand::PushClip { path, fill_rule } => {
                    let (mut bounds, mesh) = match rectangular_clip(path) {
                        Ok(bounds) => (bounds, None),
                        Err(_) => {
                            let mesh = tessellate(path, *fill_rule)?;
                            (mesh_bounds(&mesh).unwrap_or_default(), Some(mesh))
                        }
                    };
                    if let Some(parent) = clips.last() {
                        bounds = bounds.intersect(&parent.bounds);
                    }
                    clips.push(NativeClip { bounds, mesh });
                    continue;
                }
                SceneCommand::PopClip => {
                    clips.pop().ok_or("Unbalanced Mermaid clip stack")?;
                    continue;
                }
                SceneCommand::PushLayer {
                    opacity,
                    blend_mode,
                } => {
                    // GPUI exposes source-over primitives, not isolated groups.
                    // Preserve native vector output, approximating group alpha
                    // per primitive and multiply blending with source-over.
                    match blend_mode {
                        BlendMode::Normal | BlendMode::Multiply => {}
                    }
                    layers.push(layers.last().copied().unwrap_or(1.) * opacity);
                    continue;
                }
                SceneCommand::PopLayer => {
                    if layers.len() <= 1 {
                        return Err("Unbalanced Mermaid layer stack".into());
                    }
                    layers.pop();
                    continue;
                }
            };
            let mut triangles = tessellate(path, *fill_rule)?;
            for clip in &clips {
                if let Some(mesh) = &clip.mesh {
                    triangles = clip_geometry(&triangles, mesh);
                }
            }
            let bounds = mesh_bounds(&triangles);
            let paint =
                native_paint(paint, bounds.unwrap_or_default())?.opacity(*layers.last().unwrap());
            if bounds.is_some() {
                primitives.push(Primitive::Path(NativePath {
                    triangles,
                    paint,
                    clip: clips.last().map(|clip| clip.bounds),
                }));
            }
        }
        if !clips.is_empty() || layers.len() != 1 {
            return Err("Unbalanced Mermaid scene stacks".into());
        }
        Ok(Self {
            width: scene.width,
            height: scene.height,
            primitives: primitives.into(),
        })
    }

    pub(crate) fn width(&self) -> f32 {
        self.width
    }
    pub(crate) fn height(&self) -> f32 {
        self.height
    }

    /// Paint inside the shared image viewport, including its zoomed bounds.
    pub(crate) fn viewport_element(&self) -> AnyElement {
        let diagram = self.clone();
        let canvas = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let transform = fit_viewport(diagram.width, diagram.height, bounds);
                if !transform.scale.is_finite() || transform.scale <= 0. {
                    return;
                }
                for primitive in diagram.primitives.iter() {
                    let clip = match primitive {
                        Primitive::Path(path) => path.clip,
                        Primitive::Glyph { clip, .. } => *clip,
                    };
                    let mask = clip.map(|clip| ContentMask {
                        bounds: transform.bounds(clip),
                    });
                    window.with_content_mask(mask, |window| match primitive {
                        Primitive::Path(path) => {
                            if let Some(geometry) = path.path_at(&transform) {
                                window.paint_path(geometry, path.paint);
                            }
                        }
                        Primitive::Glyph {
                            image,
                            bounds: glyph,
                            ..
                        } => {
                            if let Some(Ok(frame)) = crate::image_cache::load(image, window, cx) {
                                let _ = window.paint_image(
                                    bounds,
                                    transform.bounds(*glyph),
                                    Default::default(),
                                    frame,
                                    0,
                                    false,
                                );
                            }
                        }
                    });
                }
            },
        )
        .size_full();
        div()
            .debug_selector(|| "md-mermaid-native".into())
            .absolute()
            .size_full()
            .child(canvas)
            .into_any_element()
    }
}

fn tessellate(path: &[PathCommand], fill_rule: FillRule) -> Result<Vec<Triangle>, String> {
    let fill_rule = match fill_rule {
        FillRule::NonZero => lyon_tessellation::FillRule::NonZero,
        FillRule::EvenOdd => lyon_tessellation::FillRule::EvenOdd,
    };
    let mut builder = LyonPath::builder().with_svg();
    let vertex = |x: f32, y: f32| {
        if x.is_finite() && y.is_finite() {
            Ok(math::point(x, y))
        } else {
            Err("Mermaid path has a non-finite point".to_owned())
        }
    };
    for command in path {
        match *command {
            PathCommand::MoveTo { x, y } => {
                builder.move_to(vertex(x, y)?);
            }
            PathCommand::LineTo { x, y } => {
                builder.line_to(vertex(x, y)?);
            }
            PathCommand::QuadTo { x1, y1, x, y } => {
                builder.quadratic_bezier_to(vertex(x1, y1)?, vertex(x, y)?);
            }
            PathCommand::CubicTo {
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                builder.cubic_bezier_to(vertex(x1, y1)?, vertex(x2, y2)?, vertex(x, y)?);
            }
            PathCommand::Close => builder.close(),
        }
    }
    let mut buffers = VertexBuffers::<_, u32>::new();
    FillTessellator::new()
        .tessellate_path(
            &builder.build(),
            &FillOptions::default().with_fill_rule(fill_rule),
            &mut BuffersBuilder::new(&mut buffers, Positions),
        )
        .map_err(|e| format!("Mermaid path: {e}"))?;
    let at = |i: u32| {
        let p = buffers.vertices[i as usize];
        point(px(p.x), px(p.y))
    };
    Ok(buffers
        .indices
        .chunks_exact(3)
        .filter_map(|indices| {
            let mut triangle = [at(indices[0]), at(indices[1]), at(indices[2])];
            let winding = triangle_winding(triangle);
            if !winding.is_finite() || winding == 0. {
                return None;
            }
            if winding < 0. {
                triangle.swap(1, 2);
            }
            Some(triangle)
        })
        .collect())
}

/// Intersect flat triangle meshes once at scene preparation, not every frame.
/// usvg may introduce rotated marker viewport clips even when the source only
/// declares rectangles. This also honors curved clips and holes using the same
/// fill-rule tessellation as visible paths, without any offscreen pixel layer.
fn clip_geometry(path: &[Triangle], clip: &[Triangle]) -> Vec<Triangle> {
    let masks: Vec<_> = clip
        .iter()
        .map(|triangle| (triangle, triangle_bounds(triangle)))
        .collect();
    let mut triangles = Vec::new();
    for subject in path {
        let subject_bounds = triangle_bounds(subject);
        for (mask, mask_bounds) in &masks {
            let intersection = subject_bounds.intersect(mask_bounds);
            if intersection.size.width <= px(0.) || intersection.size.height <= px(0.) {
                continue;
            }
            let mut polygon = subject.to_vec();
            for i in 0..3 {
                if polygon.is_empty() {
                    break;
                }
                let a = mask[i];
                let edge = mask[(i + 1) % 3] - a;
                let mut output = Vec::new();
                let mut previous = *polygon.last().unwrap();
                let mut previous_distance = cross(edge, previous - a);
                for current in polygon {
                    let distance = cross(edge, current - a);
                    if (distance >= 0.) != (previous_distance >= 0.) {
                        let fraction = previous_distance / (previous_distance - distance);
                        let mut crossing = previous + (current - previous) * fraction;
                        // Keep axis-aligned clip edges exact after interpolation.
                        if edge.x == px(0.) {
                            crossing.x = a.x;
                        }
                        if edge.y == px(0.) {
                            crossing.y = a.y;
                        }
                        output.push(crossing);
                    }
                    if distance >= 0. {
                        output.push(current);
                    }
                    previous = current;
                    previous_distance = distance;
                }
                polygon = output;
            }
            for i in 1..polygon.len().saturating_sub(1) {
                let triangle = [polygon[0], polygon[i], polygon[i + 1]];
                if triangle_winding(triangle) > 0. {
                    triangles.push(triangle);
                }
            }
        }
    }
    triangles
}

fn triangle_winding([a, b, c]: Triangle) -> f32 {
    cross(b - a, c - a)
}

fn cross(a: Point<Pixels>, b: Point<Pixels>) -> f32 {
    f32::from(a.x) * f32::from(b.y) - f32::from(a.y) * f32::from(b.x)
}

fn triangle_bounds(&[a, b, c]: &Triangle) -> Bounds<Pixels> {
    Bounds::from_corners(a.min(&b).min(&c), a.max(&b).max(&c))
}

fn mesh_bounds(mesh: &[Triangle]) -> Option<Bounds<Pixels>> {
    mesh.iter()
        .map(triangle_bounds)
        .reduce(|bounds, triangle| bounds.union(&triangle))
}

fn color(color: Color) -> Rgba {
    Rgba {
        r: color.r as f32 / 255.,
        g: color.g as f32 / 255.,
        b: color.b as f32 / 255.,
        a: color.a,
    }
}

fn native_paint(paint: &Paint, bounds: Bounds<Pixels>) -> Result<Background, String> {
    match paint {
        Paint::Solid(value) => Ok(color(*value).into()),
        Paint::LinearGradient { start, end, stops } => {
            if stops.len() != 2 || (start.1 - end.1).abs() > 0.001 {
                return Err("Native Mermaid supports horizontal two-stop gradients".into());
            }
            let width = f32::from(bounds.size.width);
            if width <= 0. {
                return Ok(color(stops[0].color).into());
            }
            let offset = |offset: f32| {
                // GPUI uses the clipped mesh bounds, but the stop positions are in scene space.
                (start.0 + (end.0 - start.0) * offset - f32::from(bounds.left())) / width
            };
            let mut first = linear_color_stop(color(stops[0].color), offset(stops[0].offset));
            let mut last = linear_color_stop(color(stops[1].color), offset(stops[1].offset));
            if first.percentage > last.percentage {
                std::mem::swap(&mut first, &mut last);
            }
            Ok(linear_gradient(90., first, last))
        }
    }
}

/// Only an axis-aligned rectangle can use a GPUI content mask instead of a mesh.
fn rectangular_clip(path: &[PathCommand]) -> Result<Bounds<Pixels>, String> {
    let mut points = Vec::new();
    for (index, command) in path.iter().enumerate() {
        match command {
            PathCommand::MoveTo { x, y } if index == 0 => points.push((*x, *y)),
            PathCommand::LineTo { x, y } if index > 0 => points.push((*x, *y)),
            PathCommand::Close if index + 1 == path.len() => {}
            _ => return Err("Native Mermaid requires rectangular clips".into()),
        }
    }
    if points.len() == 5 && points.first() == points.last() {
        points.pop();
    }
    if points.len() != 4 {
        return Err("Native Mermaid requires rectangular clips".into());
    }
    let left = points.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
    let top = points.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
    let right = points.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
    let bottom = points.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
    if ![(left, top), (right, top), (right, bottom), (left, bottom)]
        .iter()
        .all(|corner| points.contains(corner))
    {
        return Err("Native Mermaid requires rectangular clips".into());
    }
    for i in 0..4 {
        let (x, y) = points[i];
        let next = points[(i + 1) % 4];
        if !x.is_finite()
            || !y.is_finite()
            || (x != left && x != right)
            || (y != top && y != bottom)
            || (x != next.0 && y != next.1)
        {
            return Err("Native Mermaid requires rectangular clips".into());
        }
    }
    Ok(Bounds::new(
        point(px(left), px(top)),
        size(px(right - left), px(bottom - top)),
    ))
}

#[derive(Debug)]
struct Fit {
    scale: f32,
    origin: Point<Pixels>,
}

impl Fit {
    fn point(&self, value: Point<Pixels>) -> Point<Pixels> {
        self.origin + value * self.scale
    }

    fn bounds(&self, value: Bounds<Pixels>) -> Bounds<Pixels> {
        Bounds::from_corners(self.point(value.origin), self.point(value.bottom_right()))
    }
}

fn fit_viewport(width: f32, height: f32, bounds: Bounds<Pixels>) -> Fit {
    let scale = (f32::from(bounds.size.width) / width)
        .min(f32::from(bounds.size.height) / height)
        .max(0.);
    Fit {
        scale,
        origin: bounds.origin
            + point(
                (bounds.size.width - px(width * scale)) / 2.,
                (bounds.size.height - px(height * scale)) / 2.,
            ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    #[test]
    fn zoomed_viewport_upscales_native_geometry() {
        let fitted = fit_viewport(
            100.,
            80.,
            Bounds::new(point(px(10.), px(20.)), size(px(600.), px(520.))),
        );
        assert_eq!(fitted.scale, 6.);
        assert_eq!(fitted.origin, point(px(10.), px(40.)));
    }

    #[test]
    fn tall_diagrams_fit_height_without_clipping() {
        let fitted = fit_viewport(
            400.,
            1600.,
            Bounds::new(point(px(0.), px(0.)), size(px(130.), px(520.))),
        );
        assert_eq!(fitted.scale, 0.325);
        assert_eq!(
            fitted.point(point(px(400.), px(1600.))),
            point(px(130.), px(520.))
        );
    }

    #[test]
    fn narrow_transcript_scales_both_axes() {
        let fitted = fit_viewport(
            1000.,
            500.,
            Bounds::new(point(px(3.), px(7.)), size(px(300.), px(150.))),
        );
        assert_eq!(fitted.scale, 0.3);
        assert_eq!(
            fitted.point(point(px(1000.), px(500.))),
            point(px(303.), px(157.))
        );
    }

    #[test]
    fn empty_bounds_have_no_paintable_area() {
        let fitted = fit_viewport(
            100.,
            80.,
            Bounds::new(point(px(0.), px(0.)), size(px(0.), px(0.))),
        );
        assert_eq!(fitted.scale, 0.);
    }

    fn rectangle(left: f32, top: f32, right: f32, bottom: f32) -> Vec<PathCommand> {
        vec![
            PathCommand::MoveTo { x: left, y: top },
            PathCommand::LineTo { x: right, y: top },
            PathCommand::LineTo {
                x: right,
                y: bottom,
            },
            PathCommand::LineTo { x: left, y: bottom },
            PathCommand::Close,
        ]
    }

    fn solid_path(path: Vec<PathCommand>, fill_rule: FillRule) -> SceneCommand {
        SceneCommand::FillPath {
            path,
            fill_rule,
            paint: Paint::Solid(Color {
                r: 40,
                g: 80,
                b: 120,
                a: 0.5,
            }),
        }
    }

    impl NativeMermaid {
        fn path(&self, index: usize) -> &NativePath {
            let Primitive::Path(path) = &self.primitives[index] else {
                panic!("expected path")
            };
            path
        }
    }

    fn filled_area(path: &NativePath) -> f32 {
        path.triangles
            .iter()
            .map(|&triangle| triangle_winding(triangle).abs() / 2.)
            .sum()
    }

    #[test]
    fn glyph_holes_preserve_even_odd_and_nonzero_fill_rules() {
        let mut path = rectangle(0., 0., 10., 10.);
        path.extend(rectangle(3., 3., 7., 7.));
        for (rule, expected_area) in [(FillRule::EvenOdd, 84.), (FillRule::NonZero, 100.)] {
            let scene = Scene {
                width: 10.,
                height: 10.,
                commands: vec![solid_path(path.clone(), rule)],
            };
            let native = NativeMermaid::new(&scene).unwrap();
            let area = filled_area(native.path(0));
            assert!(
                (area - expected_area).abs() < 0.001,
                "area={area}, expected={expected_area}"
            );
        }
    }

    #[test]
    fn native_geometry_is_shareable_without_copying() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<NativeMermaid>();
        let scene = Scene {
            width: 10.,
            height: 10.,
            commands: vec![solid_path(rectangle(0., 0., 10., 10.), FillRule::NonZero)],
        };
        let native = NativeMermaid::new(&scene).unwrap();
        assert!(Arc::ptr_eq(&native.primitives, &native.clone().primitives));
        assert_eq!(
            color(Color {
                r: 0,
                g: 255,
                b: 0,
                a: 0.25
            })
            .a,
            0.25
        );
    }

    #[test]
    fn nested_rectangular_clips_intersect_and_restore() {
        let scene = Scene {
            width: 100.,
            height: 100.,
            commands: vec![
                SceneCommand::PushClip {
                    path: rectangle(0., 0., 80., 80.),
                    fill_rule: FillRule::NonZero,
                },
                SceneCommand::PushClip {
                    path: rectangle(20., 20., 100., 100.),
                    fill_rule: FillRule::NonZero,
                },
                solid_path(rectangle(0., 0., 100., 100.), FillRule::NonZero),
                SceneCommand::PopClip,
                solid_path(rectangle(0., 0., 100., 100.), FillRule::NonZero),
                SceneCommand::PopClip,
            ],
        };
        let native = NativeMermaid::new(&scene).unwrap();
        assert_eq!(
            native.path(0).clip.unwrap(),
            Bounds::new(point(px(20.), px(20.)), size(px(60.), px(60.)))
        );
        assert_eq!(
            native.path(1).clip.unwrap(),
            Bounds::new(point(px(0.), px(0.)), size(px(80.), px(80.)))
        );
    }

    #[test]
    fn rectangular_fast_path_rejects_triangles_and_invalid_scenes_fail_explicitly() {
        assert!(
            rectangular_clip(&[
                PathCommand::MoveTo { x: 0., y: 0. },
                PathCommand::LineTo { x: 10., y: 5. },
                PathCommand::LineTo { x: 0., y: 10. },
                PathCommand::Close
            ])
            .is_err()
        );
        for dimension in [0., -1., f32::NAN, f32::INFINITY] {
            assert!(
                NativeMermaid::new(&Scene {
                    width: dimension,
                    height: 100.,
                    commands: vec![]
                })
                .is_err()
            );
        }
        assert!(
            NativeMermaid::new(&Scene {
                width: 100.,
                height: 100.,
                commands: vec![SceneCommand::PopClip]
            })
            .is_err()
        );
        assert!(
            NativeMermaid::new(&Scene {
                width: 100.,
                height: 100.,
                commands: vec![SceneCommand::PopLayer]
            })
            .is_err()
        );
    }

    #[test]
    fn every_mmdr_diagram_family_tessellates_natively() {
        // Representative syntax from mmdr's family-level layout fixtures. These
        // exercise the public scene API and native tessellation together,
        // including XY clipping, Sankey gradients, strokes, and outlined text.
        let diagrams = [
            (
                "architecture",
                "architecture-beta\n  group api(icon)[API]\n  service web(icon)[Web] in api\n  service db(icon)[DB] in api\n  web:R --> L:db\n",
            ),
            (
                "block",
                "block\n  A --> B\n  A --> C\n  B --> D\n  C --> D\n",
            ),
            (
                "c4",
                "C4Context\n  Person(admin, \"Admin\")\n  System(sys, \"System\")\n  Rel(admin, sys, \"Uses\")\n  Boundary(b0, \"Boundary\") {\n    SystemDb(db, \"DB\")\n  }\n",
            ),
            (
                "class",
                "classDiagram\nclass Animal {\n+String name\n+eat()\n}\nclass Dog\nAnimal <|-- Dog : inherits\n",
            ),
            (
                "er",
                "erDiagram\nCUSTOMER ||--o{ ORDER : places\nCUSTOMER {\nstring id\nstring name\n}\nORDER {\nstring id\ndate created_at\n}\n",
            ),
            (
                "flowchart",
                "flowchart LR\n  A([Start]) --> B{Decision}\n  B -->|yes| C[/Do thing/]\n  B -->|no| D[\\\\Skip\\\\]\n  C --> E[[End]]\n  D --> E\n",
            ),
            (
                "gantt",
                "gantt\n  title Plan\n  dateFormat  YYYY-MM-DD\n  section Alpha\n  Task A : done, a1, 2026-01-01, 5d\n  Task B : after a1, 3d\n",
            ),
            (
                "gitgraph",
                "gitGraph\n  commit\n  branch feature\n  checkout feature\n  commit id:\"F1\"\n  checkout main\n  merge feature\n",
            ),
            (
                "journey",
                "journey\n  title My Journey\n  section Start\n    Step one: 5: Alice\n    Step two: 3: Alice, Bob\n",
            ),
            (
                "kanban",
                "kanban\n  todo[To Do]\n    t1[Task 1]\n  done[Done]\n    t2[Task 2]\n",
            ),
            (
                "mindmap",
                "mindmap\n  root((Root))\n    Child A\n    Child B\n      Grandchild\n",
            ),
            ("packet", "packet\n  0-7: \"Type\"\n  8-15: \"Len\"\n"),
            (
                "pie",
                "pie showData\n  title Pets\n  \"Dogs\" : 10\n  Cats : 5\n",
            ),
            (
                "quadrant",
                "quadrantChart\n  title Sample\n  x-axis Low Reach --> High Reach\n  y-axis Low Engagement --> High Engagement\n  quadrant-1 Execute\n  quadrant-2 Expand\n  quadrant-3 Monitor\n  quadrant-4 Re-evaluate\n  A : [0.2, 0.8]\n  B : [0.7, 0.3]\n",
            ),
            (
                "radar",
                "radar-beta\n  axis A, B, C\n  curve Alpha {1,2,3}\n",
            ),
            (
                "requirement",
                "requirementDiagram\n  requirement req1 {\n    id: 1\n    text: Login\n    risk: medium\n    verifymethod: test\n  }\n  requirement req2 {\n    id: 2\n    text: Session\n    risk: low\n    verifymethod: inspection\n  }\n  req1 - satisfies -> req2\n",
            ),
            ("sankey", "sankey\n  A, B, 10\n  B, C, 5\n  A, C, 2\n"),
            (
                "sequence",
                "sequenceDiagram\n  participant Alice\n  participant Bob\n  Alice->>Bob: Hello Bob\n  Bob-->>Alice: Hi Alice\n",
            ),
            (
                "state",
                "stateDiagram-v2\n[*] --> Idle\nIdle --> Active : start\nstate \"Waiting\" as Wait\nWait --> Active\n",
            ),
            (
                "timeline",
                "timeline\n  title History\n  2020 : Launch\n  2021 : Growth\n",
            ),
            ("treemap", "treemap-beta\n  Root: 100\n    Child: 40\n"),
            (
                "xychart",
                "xychart-beta\n  x-axis [Q1, Q2]\n  y-axis Units\n  bar [10, 20]\n",
            ),
            (
                "zenuml",
                "zenuml\n  Alice->Bob: Hello\n  Bob-->Alice: Reply\n",
            ),
        ];
        for (family, source) in diagrams {
            let scene = mermaid_rs_renderer::render_scene(source, Default::default())
                .unwrap_or_else(|error| panic!("{family} scene: {error}"));
            let native = NativeMermaid::new(&scene)
                .unwrap_or_else(|error| panic!("{family} native tessellation: {error}"));
            assert!(
                !native.primitives.is_empty(),
                "{family} produced no native paths"
            );
        }
    }

    #[test]
    fn native_mesh_clipping_preserves_rotated_markers_and_holes() {
        let diamond = vec![
            PathCommand::MoveTo { x: 5., y: 0. },
            PathCommand::LineTo { x: 10., y: 5. },
            PathCommand::LineTo { x: 5., y: 10. },
            PathCommand::LineTo { x: 0., y: 5. },
            PathCommand::Close,
        ];
        let mut hole = rectangle(0., 0., 10., 10.);
        hole.extend(rectangle(3., 3., 7., 7.));
        for (clip, rule, expected_area) in [
            (diamond, FillRule::NonZero, 50.),
            (hole, FillRule::EvenOdd, 84.),
        ] {
            let scene = Scene {
                width: 10.,
                height: 10.,
                commands: vec![
                    SceneCommand::PushClip {
                        path: clip,
                        fill_rule: rule,
                    },
                    solid_path(rectangle(0., 0., 10., 10.), FillRule::NonZero),
                    SceneCommand::PopClip,
                ],
            };
            let native = NativeMermaid::new(&scene).unwrap();
            let area = filled_area(native.path(0));
            assert!(
                (area - expected_area).abs() < 0.001,
                "clipped area={area}, expected={expected_area}"
            );
        }
    }

    #[test]
    fn zoomed_clipped_gradient_keeps_scene_space_stop_positions() {
        use gpui::{PaintedPath, ScaledPixels};
        use mermaid_rs_renderer::scene::GradientStop;

        let red = Color {
            r: 255,
            g: 0,
            b: 0,
            a: 1.,
        };
        let blue = Color {
            r: 0,
            g: 0,
            b: 255,
            a: 1.,
        };
        let scene = Scene {
            width: 10.,
            height: 10.,
            commands: vec![
                SceneCommand::PushClip {
                    path: vec![
                        PathCommand::MoveTo { x: 2., y: 0. },
                        PathCommand::LineTo { x: 6., y: 0. },
                        PathCommand::LineTo { x: 2., y: 10. },
                        PathCommand::Close,
                    ],
                    fill_rule: FillRule::NonZero,
                },
                SceneCommand::FillPath {
                    path: rectangle(0., 0., 10., 10.),
                    paint: Paint::LinearGradient {
                        start: (0., 0.),
                        end: (10., 0.),
                        stops: vec![
                            GradientStop {
                                offset: 0.,
                                color: red,
                            },
                            GradientStop {
                                offset: 1.,
                                color: blue,
                            },
                        ],
                    },
                    fill_rule: FillRule::NonZero,
                },
                SceneCommand::PopClip,
            ],
        };
        let native = NativeMermaid::new(&scene).unwrap();
        let primitive = native.path(0);
        let viewport = Bounds::new(point(px(13.), px(21.)), size(px(20.), px(20.)));
        let transform = fit_viewport(scene.width, scene.height, viewport);
        let path = primitive.path_at(&transform).unwrap();
        let painted = PaintedPath::new(path, 1., ContentMask { bounds: viewport }, primitive.paint);
        let mut paints = Vec::new();
        painted.append_to(&mut paints, &mut Vec::new(), &mut Vec::new());

        assert!(painted.tile_count() > 0);
        assert_eq!(
            paints[0].bounds,
            Bounds::new(
                point(ScaledPixels(17.), ScaledPixels(21.)),
                size(ScaledPixels(8.), ScaledPixels(20.))
            )
        );
        assert_eq!(
            paints[0].color,
            linear_gradient(
                90.,
                linear_color_stop(color(red), -0.5),
                linear_color_stop(color(blue), 2.),
            )
        );
    }
}
