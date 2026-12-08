//! Production scene/command coverage for the two-hole review counterexample.
use super::*;

#[test]
fn round_extrusion_uses_exact_geometry_through_desktop_and_linked_sketch_edits() {
    let mut app = S33DApp::from_ui_state(UiStateFile::default(), false);
    let plane = PlaneDef {
        origin: [4.0, -7.0, 10.0],
        ..PlaneDef::from_normal([0.0, 0.6, 0.8])
    };
    let center = [1.25, -2.75];
    let sketch = SketchFeature {
        plane,
        entities: vec![SketchEntity::Circle { c: center, r: 5.0 }],
        vertex_locks: Default::default(),
        world_xyz_coordinates: false,
        on_body: None,
    };
    let sketch_id = app.doc.alloc_id();
    app.doc.add_body(Body {
        id: sketch_id,
        name: "Circle".into(),
        kind: BodyKind::Sketch,
        feature: Feature::Sketch(sketch.clone()),
        shape: None,
        material: Material::default(),
        visible: true,
    });
    app.select_from_objects(sketch_id, false);
    app.start_extrude();
    let depth = -8.0;
    app.set_extrude_depth(depth);
    assert!(app.extrude_ctx.as_ref().unwrap().preview_error.is_none());
    app.commit_extrude();
    let exact_id = app.selected[0];
    let check_cylinder = |app: &S33DApp, radius: f64| {
        let shape = app.doc.body(exact_id).unwrap().shape.unwrap();
        let exact = app
            .kernel
            .exact_shape(shape)
            .expect("Circle must extrude analytically");
        let expected_volume = std::f64::consts::PI * radius * radius * depth.abs();
        assert!((exact.solid_volume - expected_volume).abs() < 1e-6);
        assert_eq!(exact.solid_count, 1);
        let cylinders = exact.cylinders().unwrap();
        let [wall] = cylinders.as_slice() else {
            panic!("Expected one cylinder: {cylinders:?}")
        };
        let wall_origin = glam::DVec3::new(wall[1], wall[2], wall[3]);
        let source_center = glam::DVec3::from_array(plane.to_world(center[0], center[1]));
        let relative_origin = wall_origin - source_center;
        let axial_start = relative_origin.dot(plane.normal());
        assert!(relative_origin.cross(plane.normal()).length() < 1e-6);
        assert!((axial_start - depth).abs() < 1e-6 || axial_start.abs() < 1e-6);
        assert!((wall[7] - radius).abs() < 1e-6 && (wall[8] - depth.abs()).abs() < 1e-6);
    };
    check_cylinder(&app, 5.0);

    let legacy_shape = app
        .kernel
        .extrude_region(
            &s33d_model::compute_regions(&sketch.entities)[0],
            &plane,
            depth,
        )
        .unwrap();
    let mut legacy = app.doc.body(exact_id).unwrap().clone();
    let legacy_id = app.doc.alloc_id();
    legacy.id = legacy_id;
    legacy.shape = Some(legacy_shape);
    app.doc.add_body(legacy);
    let saved = app.project_to_s33d().unwrap();
    app.load_s33d_project(&saved).unwrap();
    check_cylinder(&app, 5.0);
    let legacy_shape = app.doc.body(legacy_id).unwrap().shape.unwrap();
    assert!(app.kernel.exact_shape(legacy_shape).is_none());

    app.edit_sketch(sketch_id);
    app.sketch.as_mut().unwrap().entities[0] = SketchEntity::Polygon {
        c: center,
        r: 6.0,
        n: 7,
        rot: 0.0,
    };
    assert!(app.sync_active_sketch_edit());
    let polygon_shape = app.doc.body(exact_id).unwrap().shape.unwrap();
    assert!(app.kernel.exact_shape(polygon_shape).is_none());
    app.sketch.as_mut().unwrap().entities[0] = SketchEntity::Circle { c: center, r: 6.0 };
    app.finish_sketch();
    check_cylinder(&app, 6.0);
    let rebuilt_legacy = app.doc.body(legacy_id).unwrap().shape.unwrap();
    assert!(app.kernel.exact_shape(rebuilt_legacy).is_none());
    assert!(app.undo());
    check_cylinder(&app, 5.0);
}

#[test]
fn round_extrusion_agent_annulus_preserves_exact_bore_at_symmetric_depth() {
    let mut app = S33DApp::from_ui_state(UiStateFile::default(), false);
    let sketch = app
        .execute_agent_request(AgentRequest::new(
            json!(1),
            "sketch.create",
            json!({
                "plane": "xy",
                "entities": [
                    {"type": "circle", "center": [2.0, 3.0], "radius": 3.0},
                    {"type": "circle", "center": [2.0, 3.0], "radius": 10.0}
                ]
            }),
        ))
        .unwrap();
    let sketch_id = sketch["id"].as_u64().unwrap();
    let index = app
        .regions_of(sketch_id)
        .iter()
        .position(|region| region.holes.len() == 1)
        .unwrap();
    let solid = app
        .execute_agent_request(AgentRequest::new(
            json!(2),
            "feature.extrude",
            json!({
                "sketch_id": sketch_id,
                "region_indices": [index],
                "depth": 12.0,
                "symmetric": true,
            }),
        ))
        .unwrap();
    let id = solid["id"].as_u64().unwrap();
    let shape = app.doc.body(id).unwrap().shape.unwrap();
    let exact = app
        .kernel
        .exact_shape(shape)
        .expect("Annulus must extrude analytically");
    let expected_volume = std::f64::consts::PI * (100.0 - 9.0) * 12.0;
    assert!((exact.solid_volume - expected_volume).abs() < 1e-6);
    assert_eq!(exact.solid_count, 1);
    let walls = exact.cylinders().unwrap();
    assert_eq!(walls.len(), 2);
    assert!(walls
        .iter()
        .any(|w| (w[7] - 3.0).abs() < 1e-6 && w[9] == 1.0));
    assert!(walls
        .iter()
        .any(|w| (w[7] - 10.0).abs() < 1e-6 && w[9] == 0.0));
    let (min, max) = exact.mesh.bounds().unwrap();
    assert!((min.z + 6.0).abs() < 1e-6 && (max.z - 6.0).abs() < 1e-6);
}

#[test]
fn round_extrusion_retains_tiny_profiles_below_native_solid_tolerance() {
    let mut kernel = TruckKernel::new();
    let plane = DatumPlane::Top.def();
    let sketch = SketchFeature {
        plane,
        entities: vec![SketchEntity::Circle {
            c: [0.0, 0.0],
            r: 0.002,
        }],
        vertex_locks: Default::default(),
        world_xyz_coordinates: false,
        on_body: None,
    };
    let regions = s33d_model::compute_regions(&sketch.entities);
    assert_eq!(regions.len(), 1);
    assert!(complete_round_profile(&sketch.entities, &regions[0]).is_some());
    let depth = 0.00002;
    assert!(extrude_round_profile(&mut kernel, &plane, [0., 0.], 0., 0.002, depth).is_err());
    let shapes =
        extrude_sketch_regions(&mut kernel, &sketch, &regions, &plane, depth, true).unwrap();
    assert_eq!(shapes.len(), 1);
    assert!(kernel.exact_shape(shapes[0]).is_none());
    assert!(!kernel.tessellate(shapes[0]).unwrap().indices.is_empty());
}

#[test]
fn round_extrusion_recognizer_keeps_clipped_eccentric_and_imported_profiles() {
    let circle = SketchEntity::Circle {
        c: [0.0, 0.0],
        r: 10.0,
    };
    let clipped = [
        circle.clone(),
        SketchEntity::Line {
            a: [-11.0, 0.0],
            b: [11.0, 0.0],
        },
    ];
    let regions = s33d_model::compute_regions(&clipped);
    assert_eq!(regions.len(), 2);
    for region in regions {
        assert!(complete_round_profile(&clipped, &region).is_none());
        assert!(complete_round_profile(std::slice::from_ref(&circle), &region).is_none());
    }

    let eccentric = [
        circle.clone(),
        SketchEntity::Circle {
            c: [1.0, 0.0],
            r: 3.0,
        },
    ];
    let regions = s33d_model::compute_regions(&eccentric);
    let annulus = regions.iter().find(|r| r.holes.len() == 1).unwrap();
    assert!(complete_round_profile(&eccentric, annulus).is_none());

    let imported = [SketchEntity::Path {
        contours: vec![circle.to_chain()],
        origin: [0.0, 0.0],
        scale: 1.0,
        rot: 0.0,
        text: None,
    }];
    let regions = s33d_model::compute_regions(&imported);
    assert_eq!(regions.len(), 1);
    assert!(complete_round_profile(&imported, &regions[0]).is_none());
}

fn counterexample(scale: f64, shift: f64, world_origin: f64) -> (S33DApp, BodyId, usize) {
    let mut app = S33DApp::from_ui_state(UiStateFile::default(), false);
    let point = |x, y| [shift + x * scale, shift + y * scale];
    let id = app.doc.alloc_id();
    app.doc.add_body(Body {
        id,
        name: "Two-hole review counterexample".into(),
        kind: BodyKind::Sketch,
        feature: Feature::Sketch(SketchFeature {
            vertex_locks: Default::default(),
            plane: PlaneDef {
                origin: [world_origin, 0., 0.],
                ..DatumPlane::Top.def()
            },
            entities: vec![
                SketchEntity::Rect {
                    c1: point(0., 0.),
                    c2: point(100., 100.),
                },
                SketchEntity::Circle {
                    c: point(65., 95.),
                    r: scale,
                },
                SketchEntity::Circle {
                    c: point(85., 52.),
                    r: 5. * scale,
                },
            ],
            world_xyz_coordinates: false,
            on_body: None,
        }),
        shape: None,
        material: Material::default(),
        visible: true,
    });
    let index = app
        .regions_of(id)
        .iter()
        .position(|region| region.holes.len() == 2)
        .unwrap();
    app.select_from_objects(id, false);
    assert!(app.set_region_selection(id, vec![index]));
    (app, id, index)
}

#[test]
fn checked_two_hole_region_is_identical_for_scene_and_modeling_at_all_review_scales() {
    for (scale, shift, world_origin) in [
        (0.001, 0., 0.),
        (1., 0., 0.),
        (1000., 0., 0.),
        (1., 1e6, 0.),
        (1., 1e9, 0.),
        (0.001, 0., 1e6),
    ] {
        let (mut app, id, index) = counterexample(scale, shift, world_origin);
        let checked = app.validated_region_mesh(id, index).unwrap();
        let reference = checked.expected_area;
        app.refresh_scene();
        {
            let scene = app.scene.lock().unwrap();
            assert_eq!(scene.region_surfaces.len(), 1);
            let fill = &scene.region_surfaces[0];
            let plane = &app.body(id).unwrap().sketch().unwrap().plane;
            let mut actual = 0.;
            for indices in fill.indices.chunks_exact(3) {
                let [a, b, c] = [indices[0], indices[1], indices[2]]
                    .map(|index| glam::DVec3::from_array(fill.positions[index as usize]));
                actual += (b - a).cross(c - a).length() * 0.5;
                for position in [a, b, c] {
                    let distance =
                        (position - glam::DVec3::from_array(plane.origin)).dot(plane.normal());
                    assert!(
                        distance.abs() < 1e-12,
                        "no physical normal offset: {distance}"
                    );
                }
            }
            assert!(
                (actual - reference).abs() <= reference * 1e-7,
                "scale={scale}, shift={shift}: scene={actual}, expected={reference}"
            );
            assert!(!scene.region_lines.positions.is_empty());
        }
        let (_, _, regions, indices) = app.selected_profile_source("Extrude").unwrap();
        assert_eq!(indices, vec![index]);
        assert_eq!(regions[0].holes.len(), 2);
        let again = app.validated_region_mesh(id, index).unwrap();
        assert!(
            Arc::ptr_eq(&checked, &again),
            "render and modeling reuse checked geometry"
        );
    }
}

#[test]
fn geometry_edit_cannot_leave_an_old_filled_region_in_the_scene() {
    let (mut app, id, index) = counterexample(1., 0., 0.);
    let original = app.validated_region_mesh(id, index).unwrap();
    app.refresh_scene();
    let Feature::Sketch(sketch) = &mut app.doc.body_mut(id).unwrap().feature else {
        unreachable!()
    };
    sketch.entities[1] = SketchEntity::Circle {
        c: [65., 95.],
        r: 2.,
    };
    app.bump_scene();
    app.refresh_scene();
    assert!(app.scene.lock().unwrap().region_surfaces.is_empty());
    let index = app
        .regions_of(id)
        .iter()
        .position(|region| region.holes.len() == 2)
        .unwrap();
    assert!(app.set_region_selection(id, vec![index]));
    let revised = app.validated_region_mesh(id, index).unwrap();
    assert!(!Arc::ptr_eq(&original, &revised));
    assert!(revised.expected_area < original.expected_area);
}

#[test]
fn invalid_cap_aborts_all_regions_before_allocating_a_solid() {
    let mut kernel = TruckKernel::new();
    let valid = Region2D::new(vec![[0., 0.], [10., 0.], [10., 10.], [0., 10.]]);
    let invalid = Region2D {
        outer: valid.outer.clone(),
        holes: vec![vec![[9., 4.], [11., 4.], [11., 6.], [9., 6.]]],
    };
    let sketch = SketchFeature {
        vertex_locks: Default::default(),
        plane: DatumPlane::Top.def(),
        entities: vec![],
        world_xyz_coordinates: false,
        on_body: None,
    };
    let count = kernel.shape_count();
    let error = build_extrude_shape(
        &mut kernel,
        &sketch,
        &[valid, invalid],
        &ExtrudeParams {
            depth: 2.,
            symmetric: false,
            bevel: 0.,
        },
        true,
    )
    .unwrap_err();
    assert!(error.contains("region 1"), "{error}");
    assert_eq!(kernel.shape_count(), count);
}

#[test]
fn text_region_failure_is_an_error_without_partial_group_selection() {
    let (mut app, id, index) = counterexample(1., 0., 0.);
    let text = crate::sketch_text::outline_text("B8", crate::sketch_text::FONTS[0], 10., [0., 0.])
        .unwrap();
    let Feature::Sketch(sketch) = &mut app.doc.body_mut(id).unwrap().feature else {
        unreachable!()
    };
    sketch.entities = vec![text];
    let revision = s33d_model::entities_fingerprint(&sketch.entities);
    // Inject a rejected region to exercise the consumer's failure branch,
    // independently of the polygonizer and the backend's own tests.
    let invalid = Region2D::new(vec![[0., 0.], [2., 2.], [0., 2.], [2., 0.]]);
    app.regions_cache.insert(id, (revision, vec![invalid]));
    let before = (app.selected.clone(), app.selected_regions.clone());
    assert!(app.text_region_group(id, index).is_err());
    assert_eq!((app.selected.clone(), app.selected_regions.clone()), before);
}

#[test]
fn opening_a_document_resets_cached_failures_and_their_notification_state() {
    let (mut app, id, index) = counterexample(1., 0., 0.);
    let revision =
        s33d_model::entities_fingerprint(&app.body(id).unwrap().sketch().unwrap().entities);
    let invalid = Region2D::new(vec![[0., 0.], [2., 2.], [0., 2.], [2., 0.]]);
    assert!(app
        .region_mesh_cache
        .resolve(id, revision, index, &invalid)
        .0
        .is_err());
    assert!(
        !app.region_mesh_cache
            .resolve(id, revision, index, &invalid)
            .1
    );
    app.reset_document_tools();
    let (result, fresh) = app.region_mesh_cache.resolve(id, revision, index, &invalid);
    assert!(result.is_err());
    assert!(
        fresh,
        "the newly opened document must receive its own warning"
    );
}

/// Reproducible saved input for a real desktop double-click acceptance pass.
#[test]
#[ignore = "writes the explicit S33D_REGION_FIXTURE path for desktop acceptance"]
fn write_region_desktop_fixture() {
    let path =
        PathBuf::from(std::env::var_os("S33D_REGION_FIXTURE").expect("explicit output path"));
    let (mut app, _, _) = counterexample(1., 0., 0.);
    app.clear_region_selection();
    app.selected.clear();
    app.doc.rename("Two-hole region acceptance");
    app.camera.target = glam::Vec3::new(50., 0., -50.);
    app.camera.eye = glam::Vec3::new(50., 180., -50.);
    app.camera.up = glam::Vec3::NEG_Z;
    app.camera.ortho = true;
    app.camera.ortho_half = 70.;
    app.save_project_to_path(&path).unwrap();
    assert!(path.is_file());
}
