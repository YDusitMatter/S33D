//! Difference results must remain usable after exporting an actual solid mesh.

use crate::{
    mesh_io, occt::ExactShape, Axis2D, DatumPlane, GeometryKernel, KernelError, MeshData, Region2D,
    ShapeId, TruckKernel,
};
use glam::{DVec2, DVec3, Mat4, Vec3};
use std::collections::HashMap;
use std::f64::consts::{PI, TAU};
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};

const SIDES: usize = 96;
const BORE_RADIUS: f64 = 5.0;
const FRUSTUM_HEIGHT: f64 = 20.0;

fn revolved_solid(
    kernel: &mut TruckKernel,
    bottom_radius: f64,
    top_radius: f64,
    height: f64,
    bottom: f64,
) -> ShapeId {
    let mut plane = DatumPlane::Front.def();
    plane.origin[1] = bottom;
    kernel
        .revolve_region(
            &Region2D::new(vec![
                [0.0, 0.0],
                [bottom_radius, 0.0],
                [top_radius, height],
                [0.0, height],
            ]),
            &plane,
            &Axis2D {
                point: [0.0, 0.0],
                dir: [0.0, 1.0],
            },
            360.0,
        )
        .unwrap()
}

fn legacy_cylinder(kernel: &mut TruckKernel, offset: f64) -> ShapeId {
    let mut plane = DatumPlane::Top.def();
    plane.origin[0] = offset;
    let ring = (0..SIDES)
        .map(|side| {
            let angle = TAU * side as f64 / SIDES as f64;
            [BORE_RADIUS * angle.cos(), BORE_RADIUS * angle.sin()]
        })
        .collect();
    kernel
        .extrude_region(&Region2D::new(ring), &plane, 24.0)
        .unwrap()
}

fn roundtrip_stl(kernel: &TruckKernel, solid: ShapeId, case: &str) -> MeshData {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "s33d-subtract-{}-{}.stl",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let stl = path.to_str().unwrap();
    kernel
        .export_stl(solid, stl)
        .unwrap_or_else(|error| panic!("{case}: STL export failed: {error}"));
    let imported = mesh_io::read_stl(stl);
    std::fs::remove_file(path).unwrap();
    let mut imported = imported.unwrap_or_else(|error| panic!("{case}: STL read failed: {error}"));
    assert_eq!(imported.len(), 1, "{case}: expected one imported STL mesh");
    let mut mesh = imported.pop().unwrap();
    // STL stores separate vertices for every triangle. Match coincident
    // positions as a consumer would when reconstructing shell connectivity.
    mesh.weld(1e-5);
    mesh
}

fn assert_closed_volume(mesh: &MeshData, expected_volume: f64, case: &str) {
    assert!(!mesh.is_empty(), "{case}: empty STL mesh");
    let mut directions: HashMap<[u32; 2], [u32; 2]> = HashMap::new();
    let mut volume = 0.0;
    for triangle in mesh.indices.chunks_exact(3) {
        let vertex = |index| DVec3::from_array(mesh.positions[index as usize].map(f64::from));
        let (a, b, c) = (
            vertex(triangle[0]),
            vertex(triangle[1]),
            vertex(triangle[2]),
        );
        assert!(
            (b - a).cross(c - a).length_squared() > 0.0,
            "{case}: invalid STL triangle"
        );
        volume += a.dot(b.cross(c)) / 6.0;
        for (start, end) in [
            (triangle[0], triangle[1]),
            (triangle[1], triangle[2]),
            (triangle[2], triangle[0]),
        ] {
            let (edge, winding) = if start < end {
                ([start, end], 0)
            } else {
                ([end, start], 1)
            };
            directions.entry(edge).or_default()[winding] += 1;
        }
    }
    let bad_edges = directions
        .values()
        .filter(|&&counts| counts != [1, 1])
        .count();
    assert_eq!(
        bad_edges, 0,
        "{case}: open, non-manifold or inconsistently wound STL edges"
    );
    // Allow the existing curved-wall meshing deflection. The valid coaxial
    // control differs from the analytic volume by about 0.94 percent.
    assert!(
        (volume - expected_volume).abs() / expected_volume < 0.015,
        "{case}: STL volume {volume:.6} mm³, expected about {expected_volume:.6} mm³"
    );
}

fn vertical_ray_hits(mesh: &MeshData, point: DVec2) -> bool {
    // A vertical ray spanning the object's full height intersects a triangle
    // exactly when the point is inside its projection onto the XZ plane.
    mesh.indices.chunks_exact(3).any(|triangle| {
        let project = |index| {
            let [x, _, z] = mesh.positions[index as usize].map(f64::from);
            DVec2::new(x, z)
        };
        let a = project(triangle[0]);
        let ab = project(triangle[1]) - a;
        let ac = project(triangle[2]) - a;
        let determinant = ab.perp_dot(ac);
        if determinant.abs() < 1e-12 {
            return false;
        }
        let ap = point - a;
        let u = ap.perp_dot(ac) / determinant;
        let v = ab.perp_dot(ap) / determinant;
        u >= 0.0 && v >= 0.0 && u + v <= 1.0
    })
}

fn assert_open_bore(mesh: &MeshData, offset: f64, radii: [f64; 5], case: &str) {
    let hits = radii
        .into_iter()
        .flat_map(|radius| {
            (0..SIDES).map(move |side| {
                let angle = TAU * (side as f64 + 0.37) / SIDES as f64;
                DVec2::new(offset + radius * angle.cos(), radius * angle.sin())
            })
        })
        .filter(|&ray| vertical_ray_hits(mesh, ray))
        .count();
    assert_eq!(hits, 0, "{case}: triangles cross the through bore");
}

fn nominal_bored_volume() -> f64 {
    let frustum = PI * FRUSTUM_HEIGHT * (100.0 + 50.0 + 25.0) / 3.0;
    let polygon_area = 0.5 * SIDES as f64 * BORE_RADIUS.powi(2) * (TAU / SIDES as f64).sin();
    frustum - FRUSTUM_HEIGHT * polygon_area
}

#[test]
fn subtract_eccentric_frusta_keep_exact_geometry_and_export_closed_stls() {
    let mut kernel = TruckKernel::new();
    let target = revolved_solid(&mut kernel, 10.0, BORE_RADIUS, FRUSTUM_HEIGHT, 0.0);
    for offset in [0.0, 0.00002, 0.0002] {
        let case = format!("cutter offset {offset} mm");
        let tool = legacy_cylinder(&mut kernel, offset);
        let cut = kernel
            .boolean_subtract(target, tool)
            .unwrap_or_else(|error| panic!("{case}: exact subtraction failed: {error}"));
        let exact = kernel
            .exact_shape(cut)
            .expect("subtraction must keep the exact curves");
        let mesh = roundtrip_stl(&kernel, cut, &case);
        assert_closed_volume(&mesh, nominal_bored_volume(), &case);
        assert_open_bore(&mesh, offset, [1.0, 3.0, 4.0, 4.7, 4.9], &case);
        let brep = exact.brep.clone();
        let restored = kernel.restore_exact(&brep).unwrap();
        let case = format!("{case}, reopened B-Rep");
        let mesh = roundtrip_stl(&kernel, restored, &case);
        assert_closed_volume(&mesh, nominal_bored_volume(), &case);
        assert_open_bore(&mesh, offset, [1.0, 3.0, 4.0, 4.7, 4.9], &case);
        kernel.delete(restored);
    }
}

#[test]
fn subtract_with_a_previously_cut_legacy_tool_exports_an_open_annulus() {
    let case = "subtracting a legacy cutter after boring it";
    let mut kernel = TruckKernel::new();
    let target = revolved_solid(&mut kernel, 10.0, BORE_RADIUS, FRUSTUM_HEIGHT, 0.0);
    let offset = 0.00002;
    let legacy = legacy_cylinder(&mut kernel, offset);
    let drill = revolved_solid(&mut kernel, 2.0, 2.0, 24.0, -2.0);
    let tool = kernel
        .boolean_subtract(legacy, drill)
        .unwrap_or_else(|error| panic!("{case}: preparing the cutter failed: {error}"));
    assert!(
        kernel.exact_shape(tool).is_some(),
        "{case}: the cutter must exercise a second subtraction of exact stored geometry"
    );
    let cut = kernel
        .boolean_subtract(target, tool)
        .unwrap_or_else(|error| panic!("{case}: exact subtraction failed: {error}"));
    assert!(
        kernel.exact_shape(cut).is_some(),
        "{case}: exact curves were lost"
    );
    let mesh = roundtrip_stl(&kernel, cut, case);
    assert_closed_volume(
        &mesh,
        nominal_bored_volume() + PI * 4.0 * FRUSTUM_HEIGHT,
        case,
    );
    assert_open_bore(&mesh, offset, [2.25, 3.0, 4.0, 4.7, 4.9], case);
    assert!(
        vertical_ray_hits(&mesh, DVec2::new(0.31, 0.22)),
        "{case}: material inside the annular cut was lost"
    );
}

fn assert_selectable_exact_faces(shape: &ExactShape, bottom: f32, case: &str) {
    assert_eq!(shape.solid_count, 1, "{case}: expected one exact solid");
    assert_eq!(
        shape.planar_faces.len(),
        shape.face_count as usize,
        "{case}: missing native face classifications"
    );
    assert_eq!(
        shape.triangle_faces.len(),
        shape.mesh.triangle_count(),
        "{case}: missing native faces for display triangles"
    );
    assert!(
        shape.planar_faces.iter().any(|&planar| !planar),
        "{case}: the exact curved frustum wall was lost"
    );
    let mut faces_used = vec![false; shape.face_count as usize];
    let mut bottom_face = None;
    for (triangle, &face) in shape
        .mesh
        .indices
        .chunks_exact(3)
        .zip(&shape.triangle_faces)
    {
        let face = face as usize;
        assert!(face < faces_used.len(), "{case}: invalid native face ID");
        faces_used[face] = true;
        if triangle
            .iter()
            .all(|&vertex| (shape.mesh.positions[vertex as usize][1] - bottom).abs() < 1e-5)
        {
            assert!(shape.planar_faces[face], "{case}: bottom cap is not planar");
            assert_eq!(
                *bottom_face.get_or_insert(face),
                face,
                "{case}: bottom-cap triangles disagree on their native face"
            );
        }
    }
    assert!(bottom_face.is_some(), "{case}: no selectable bottom cap");
    assert!(
        faces_used.iter().all(|&used| used),
        "{case}: a native face had no selectable triangles"
    );
}

#[test]
fn subtract_exact_eccentric_frusta_keep_faces_and_through_bore_after_y_translation_and_reopen() {
    let mut kernel = TruckKernel::new();
    let target = revolved_solid(&mut kernel, 10.0, BORE_RADIUS, FRUSTUM_HEIGHT, 0.0);
    for offset in [0.002, 0.02] {
        let case = format!("exact cutter offset {offset} mm");
        let tool = legacy_cylinder(&mut kernel, offset);
        let cut = kernel
            .boolean_subtract(target, tool)
            .unwrap_or_else(|error| panic!("{case}: exact subtraction failed: {error}"));
        let original = kernel
            .exact_shape(cut)
            .unwrap_or_else(|| panic!("{case}: subtraction lost its native B-Rep"));
        assert_selectable_exact_faces(original, 0.0, &case);
        let original_volume = original.solid_volume;
        assert!(
            (original_volume - nominal_bored_volume()).abs() < 0.15,
            "{case}: unexpected exact volume {original_volume:.6} mm³"
        );

        let cut_brep = original.brep.clone();
        let cut = kernel.restore_exact(&cut_brep).unwrap();
        let moved = kernel
            .transform(cut, &Mat4::from_translation(Vec3::Y * 2.0))
            .unwrap_or_else(|error| panic!("{case}: translating Y by 2 mm failed: {error}"));
        let moved_exact = kernel
            .exact_shape(moved)
            .unwrap_or_else(|| panic!("{case}: translation lost its native B-Rep"));
        assert_selectable_exact_faces(moved_exact, 2.0, &case);
        let moved_brep = moved_exact.brep.clone();
        let reopened = kernel.restore_exact(&moved_brep).unwrap_or_else(|error| {
            panic!("{case}: reopening the translated result failed: {error}")
        });
        let exact = kernel.exact_shape(reopened).unwrap();
        assert_selectable_exact_faces(exact, 2.0, &case);
        assert!(
            (exact.solid_volume - original_volume).abs() < 1e-5,
            "{case}: translation or reopening changed the exact volume"
        );
        let mesh = roundtrip_stl(&kernel, reopened, &case);
        let (min, max) = mesh.bounds().unwrap();
        assert!(
            (min.y - 2.0).abs() < 1e-5 && (max.y - 22.0).abs() < 1e-5,
            "{case}: STL did not preserve the Y translation"
        );
        assert_closed_volume(&mesh, original_volume, &case);
        assert_open_bore(&mesh, offset, [1.0, 3.0, 4.0, 4.7, 4.9], &case);
    }
}

#[test]
fn restoring_an_untagged_legacy_subtraction_never_exports_the_blocked_bore() {
    // Legacy OCCT refined-cut output from the synthetic 10/5 mm, 20 mm tall
    // frustum and the 96-sided radius-5 tool offset by 0.00002 mm. The old
    // default tessellation of these persisted faces blocked 109 of 480 rays.
    let mut legacy_brep = String::new();
    flate2::read::GzDecoder::new(
        &include_bytes!("../tests/fixtures/subtract-legacy-tangent.brep.gz")[..],
    )
    .read_to_string(&mut legacy_brep)
    .unwrap();
    assert!(!legacy_brep.contains("S33D_SUBTRACT_MESH_V1"));
    let mut kernel = TruckKernel::new();
    let case = "untagged legacy subtraction";
    let restored = kernel.restore_exact(&legacy_brep).unwrap();
    let shape = kernel.exact_shape(restored).unwrap();
    assert!(shape.brep.contains("S33D_SUBTRACT_MESH_V1"));
    assert_selectable_exact_faces(shape, 0.0, case);
    assert!((shape.solid_volume - nominal_bored_volume()).abs() < 0.15);
    let original_volume = shape.solid_volume;
    let moved = kernel
        .transform(restored, &Mat4::from_translation(Vec3::Y * 2.0))
        .unwrap();
    let moved_shape = kernel.exact_shape(moved).unwrap();
    assert_selectable_exact_faces(moved_shape, 2.0, case);
    let mesh = roundtrip_stl(&kernel, moved, case);
    assert_closed_volume(&mesh, original_volume, case);
    assert_open_bore(&mesh, 0.00002, [1.0, 3.0, 4.0, 4.7, 4.9], case);
    let cap_area: f64 = mesh
        .indices
        .chunks_exact(3)
        .map(|triangle| {
            let p = |index: usize| {
                DVec3::from_array(mesh.positions[triangle[index] as usize].map(f64::from))
            };
            let (a, b, c) = (p(0), p(1), p(2));
            if [a, b, c]
                .iter()
                .all(|vertex| (vertex.y - 22.0).abs() < 1e-5)
            {
                0.5 * (b - a).cross(c - a).length()
            } else {
                0.0
            }
        })
        .sum();
    assert!(
        (cap_area - 0.05602).abs() < 0.005,
        "end cap area {cap_area} mm²"
    );

    let recovered = kernel
        .restore_subtraction_geometry(&legacy_brep, "rejected mesh")
        .unwrap();
    assert!(matches!(
        kernel.tessellate(recovered),
        Err(KernelError::SubtractTessellation(_))
    ));
    let exact = kernel.exact_shape(recovered).unwrap();
    assert!((exact.solid_volume - original_volume).abs() < 1e-5);
    assert!(exact.export_step_z_up().unwrap().contains("ISO-10303-21"));
}

fn subtraction_box(kernel: &mut TruckKernel, min: [f64; 3], max: [f64; 3], exact: bool) -> ShapeId {
    let mut plane = DatumPlane::Top.def();
    // The Top plane's local Y points along world -Z.
    plane.origin = [min[0], min[1], max[2]];
    let width = max[0] - min[0];
    let depth = max[2] - min[2];
    let region = Region2D::new(vec![[0.0, 0.0], [width, 0.0], [width, depth], [0.0, depth]]);
    let seed = kernel
        .extrude_region(&region, &plane, max[1] - min[1])
        .unwrap();
    let mesh = kernel.tessellate(seed).unwrap();
    kernel.delete(seed);
    if exact {
        kernel.insert_exact(ExactShape::from_faceted_mesh(&mesh).unwrap())
    } else {
        kernel.insert_mesh(mesh)
    }
}

#[test]
fn subtraction_distinguishes_no_material_removed_from_a_fully_removed_target() {
    for (target_exact, cutter_exact) in [(true, true), (false, false), (true, false), (false, true)]
    {
        let case = format!("target exact: {target_exact}, cutter exact: {cutter_exact}");
        let mut kernel = TruckKernel::new();
        let target = subtraction_box(&mut kernel, [0.0; 3], [10.0; 3], target_exact);
        let separated = subtraction_box(&mut kernel, [20.0; 3], [30.0; 3], cutter_exact);
        let enclosing = subtraction_box(&mut kernel, [-1.0; 3], [11.0; 3], cutter_exact);
        let count = kernel.shape_count();

        let unchanged = kernel.boolean_subtract(target, separated);
        assert!(
            matches!(&unchanged, Err(KernelError::SubtractNoMaterial)),
            "{case}: separated cutter returned {unchanged:?}"
        );
        assert_eq!(
            kernel.shape_count(),
            count,
            "{case}: unchanged cut inserted a shape"
        );

        let fully_removed = kernel.boolean_subtract(target, enclosing);
        assert!(
            matches!(&fully_removed, Err(KernelError::SubtractRemovedTarget)),
            "{case}: enclosing cutter returned {fully_removed:?}"
        );
        assert_eq!(
            kernel.shape_count(),
            count,
            "{case}: empty cut inserted a shape"
        );
    }
}

#[test]
fn subtraction_counts_two_material_pieces_after_a_split_cut() {
    for exact in [true, false] {
        let case = format!("split cut, exact operands: {exact}");
        let mut kernel = TruckKernel::new();
        let target = subtraction_box(&mut kernel, [0.0; 3], [10.0; 3], exact);
        let cutter = subtraction_box(&mut kernel, [4.0, -1.0, -1.0], [6.0, 11.0, 11.0], exact);
        let result = kernel
            .boolean_subtract(target, cutter)
            .unwrap_or_else(|error| panic!("{case}: subtraction failed: {error}"));
        assert_eq!(
            kernel.exact_shape(result).is_some(),
            exact,
            "{case}: unexpected result representation"
        );
        assert_eq!(kernel.subtraction_solid_count(result), Some(2), "{case}");
        let mesh = roundtrip_stl(&kernel, result, &case);
        assert_closed_volume(&mesh, 800.0, &case);
    }
}
