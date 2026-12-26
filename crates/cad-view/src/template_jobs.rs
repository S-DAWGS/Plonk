//! Build a GRIDHAUS parameter change without blocking the window thread.
use crate::{gridhaus, params::Params, template_meshes::Prepared};
use cad_model::{Body, BodyId, Document};
use cad_plop::Engine;
use std::sync::mpsc::{self, Receiver};

pub struct Job {
    before_bodies: Vec<Body>,
    before_ids: Vec<BodyId>,
    before_params: Vec<String>,
    before_animation: cad_model::Animation,
    before_names: Vec<String>,
    params: Params,
    name: String,
    receive: Receiver<Result<(Vec<gridhaus::Part>, Prepared), String>>,
}

impl Job {
    pub fn start(doc: &Document, params: Params, name: String, engine: Engine) -> Result<Self, String> {
        Self::start_verified(doc, params, name, engine, Vec::new())
    }

    fn start_verified(
        doc: &Document, params: Params, name: String, engine: Engine, verified: Vec<Body>,
    ) -> Result<Self, String> {
        gridhaus::template_ids(doc)?;
        let mut bytes = Vec::new();
        cad_io::encode(doc, &mut bytes).map_err(|e| e.to_string())?;
        let values = params.values.clone();
        let (send, receive) = mpsc::channel();
        std::thread::spawn(move || {
            let result = (|| {
                let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
                let mut copy = cad_io::decode(text)?;
                let originals = copy.bodies().to_vec();
                let mut requested = Params::read(&copy);
                requested.values = values;
                let kernel = crate::engine_setting::Kernel::with_engine(engine);
                gridhaus::rebuild_with_verified(&requested, &mut copy, &kernel, "Build drawer cell", &verified)?;
                let mut parts = Vec::new();
                let mut meshes = Vec::new();
                for id in gridhaus::template_ids(&copy)? {
                    let body = &copy.bodies()[copy.index_of(id).ok_or("A template body no longer exists")?];
                    if !originals.contains(body) {
                        let shape = kernel.evaluate(body);
                        let shape = shape.as_ref().as_ref().map_err(Clone::clone)?;
                        meshes.push((body.clone(), (*shape.mesh.mesh).clone()));
                    }
                    parts.push((copy.body_info(id).name, body.clone(), copy.animation().keys(id).to_vec()));
                }
                Ok((parts, meshes))
            })();
            let _ = send.send(result);
        });
        Ok(Self::with_result(doc, params, name, receive))
    }

    pub fn start_with_cached(
        doc: &Document, params: Params, name: String, engine: Engine,
        cache: &crate::template_meshes::TemplateMeshes,
    ) -> Result<Self, String> {
        gridhaus::template_ids(doc)?;
        if let Some(result) = gridhaus::cached_open(&params, doc, cache) {
            let (send, receive) = mpsc::channel();
            let _ = send.send(Ok(result));
            return Ok(Self::with_result(doc, params, name, receive));
        }
        // Only recipes in the current document and present in the verified
        // prepared cache qualify. All changed or uncached parts still rebuild.
        let verified = doc.bodies().iter().filter(|body| cache.cached(body).is_some()).cloned().collect();
        Self::start_verified(doc, params, name, engine, verified)
    }

    fn with_result(
        doc: &Document, params: Params, name: String,
        receive: Receiver<Result<(Vec<gridhaus::Part>, Prepared), String>>,
    ) -> Self {
        Self {
            before_bodies: doc.bodies().to_vec(), before_ids: doc.ids().collect(),
            before_params: doc.params().to_vec(), before_animation: doc.animation().clone(),
            before_names: doc.ids().map(|id| doc.body_info(id).name).collect(),
            params, name, receive,
        }
    }

    pub fn poll(&self) -> Option<Result<(Vec<gridhaus::Part>, Prepared), String>> {
        match self.receive.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("Template build stopped.".into())),
        }
    }

    pub fn apply(self, doc: &mut Document, parts: Vec<gridhaus::Part>) -> Result<(), String> {
        if doc.bodies() != self.before_bodies || doc.params() != self.before_params
            || doc.animation() != &self.before_animation
            || !doc.ids().map(|id| doc.body_info(id).name).eq(self.before_names.iter().cloned())
            || !doc.ids().eq(self.before_ids.iter().copied()) {
            return Err("The scene changed while the template was building. Try the change again.".into());
        }
        let ids = gridhaus::template_ids(doc)?;
        doc.change_template_assembly(self.params.lines(), &ids, parts).map_err(str::to_owned)?;
        doc.name_last_step(&self.name);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn finish(job: &Job) -> Result<(Vec<gridhaus::Part>, Prepared), String> {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(result) = job.poll() { return result; }
            assert!(Instant::now() < deadline, "Template job timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    #[ignore]
    fn measure_dimension_change() {
        let mut sync_times = Vec::new();
        let mut dispatch_times = Vec::new();
        let mut ready_times = Vec::new();
        for _ in 0..3 {
            let mut doc = gridhaus::template();
            let mut params = Params::read(&doc);
            params.set_ui("width", 240.);
            let kernel = crate::engine_setting::Kernel::default();
            let start = Instant::now();
            params.commit(&mut doc, &kernel, "Width").unwrap();
            sync_times.push(start.elapsed().as_secs_f64() * 1000.);

            let mut doc = gridhaus::template();
            let start = Instant::now();
            let job = Job::start(&doc, params, "Width".into(), Engine::default()).unwrap();
            dispatch_times.push(start.elapsed().as_secs_f64() * 1000.);
            let (parts, _) = finish(&job).unwrap();
            job.apply(&mut doc, parts).unwrap();
            ready_times.push(start.elapsed().as_secs_f64() * 1000.);
        }
        for (label, mut times) in [("sync", sync_times), ("dispatch", dispatch_times), ("ready", ready_times)] {
            times.sort_by(f64::total_cmp);
            eprintln!("{label}_median_ms={:.2}", times[1]);
        }
    }

    fn prepared_cache(doc: &Document, kernel: &crate::engine_setting::Kernel) -> crate::template_meshes::TemplateMeshes {
        let prepared = doc.bodies().iter().map(|body| {
            let exact = kernel.evaluate(body);
            (body.clone(), (*exact.as_ref().as_ref().unwrap().mesh.mesh).clone())
        }).collect();
        let mut cache = crate::template_meshes::TemplateMeshes::default();
        cache.install(prepared);
        cache
    }

    #[test]
    #[ignore]
    fn measure_open_and_pull_change() {
        for (parameter, value) in [("open", 0.5), ("pull", 1.)] {
            for cached in [false, true] {
                let mut times = Vec::new();
                for _ in 0..3 {
                    let mut doc = gridhaus::template();
                    let kernel = crate::engine_setting::Kernel::default();
                    let cache = cached.then(|| prepared_cache(&doc, &kernel));
                    let mut params = Params::read(&doc);
                    params.set_ui(parameter, value);
                    let start = Instant::now();
                    let job = match &cache {
                        Some(cache) => Job::start_with_cached(&doc, params, "Measure".into(), Engine::default(), cache),
                        None => Job::start(&doc, params, "Measure".into(), Engine::default()),
                    }.unwrap();
                    let (parts, prepared) = finish(&job).unwrap();
                    job.apply(&mut doc, parts).unwrap();
                    times.push(start.elapsed().as_secs_f64() * 1000.);
                    assert!(!prepared.is_empty());
                }
                times.sort_by(f64::total_cmp);
                eprintln!("{parameter}_cached_{cached}_ready_median_ms={:.2}", times[1]);
            }
        }
    }

    #[test]
    fn configured_gridhaus_magnet_pockets_worker_matches_sync_and_undo() {
        for engine in [Engine::Occt, Engine::Plop] {
            let kernel = crate::engine_setting::Kernel::with_engine(engine);
            let mut doc = gridhaus::template();
            let mut initial = Params::read(&doc); initial.set_ui("stack_ports", 1.);
            initial.commit(&mut doc, &kernel, "Stack ports").unwrap();
            let old = doc.bodies().to_vec(); let old_params = doc.params().to_vec(); let history = doc.history_depth();
            let ids: Vec<_> = doc.ids().collect(); let animation = doc.animation().clone();
            let cache = prepared_cache(&doc, &kernel);
            let mut requested = Params::read(&doc);
            requested.set_ui("magnet_diameter", 6.1); requested.set_ui("magnet_depth", 3.2);
            let mut bytes = Vec::new(); cad_io::encode(&doc, &mut bytes).unwrap();
            let mut sync = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
            requested.commit(&mut sync, &kernel, "Pocket sizes").unwrap();
            let job = Job::start_with_cached(&doc, requested.clone(), "Pocket sizes".into(), engine, &cache).unwrap();
            let (parts, prepared) = finish(&job).unwrap(); assert_eq!(prepared.len(),1);
            job.apply(&mut doc, parts).unwrap();
            assert_eq!(doc.bodies(),sync.bodies()); assert_eq!(doc.params(),sync.params());
            assert_eq!(doc.bodies()[1],old[1]); assert_eq!(doc.animation(), &animation); assert_eq!(doc.ids().collect::<Vec<_>>(), ids);
            assert_eq!(doc.history_depth(), history+1);
            let mut invalid=requested.clone(); invalid.values.iter_mut().find(|(name,_)| name=="magnet_depth").unwrap().1=5.1;
            assert!(invalid.commit(&mut doc,&kernel,"Invalid depth").is_err()); assert_eq!(doc.history_depth(),history+1);
            assert!(doc.undo()); assert_eq!(doc.bodies(),old); assert_eq!(doc.params(),old_params);
            assert!(doc.redo()); assert_eq!(doc.bodies(),sync.bodies()); assert_eq!(Params::read(&doc).value("magnet_depth"),Some(3.2));
        }
    }

    #[test]
    fn cached_rigid_open_moves_exact_mesh_and_recipe_in_one_undo_step() {
        let mut doc = gridhaus::template();
        let kernel = crate::engine_setting::Kernel::default();
        let cache = prepared_cache(&doc, &kernel);
        let old = doc.bodies().to_vec();
        let drawer = old[1].clone();
        let source = cache.cached(&drawer).unwrap();
        let old_shape = kernel.evaluate(&drawer);
        let volume = old_shape.as_ref().as_ref().unwrap().facts.volume;
        let mut params = Params::read(&doc);
        params.set_ui("open", 0.5);
        let delta = -0.67 * params.value("depth").unwrap() * 0.5;
        let before = doc.history_depth();
        let keys = doc.animation().keys(doc.id_at(1).unwrap()).to_vec();
        let job = Job::start_with_cached(&doc, params.clone(), "Open".into(), Engine::default(), &cache).unwrap();
        let (parts, prepared) = job.poll().expect("cached opening must be immediately ready").unwrap();
        assert_eq!(prepared.len(), 1);
        let (recipe, mesh) = &prepared[0];
        assert_eq!(mesh.triangles, source.triangles);
        assert_eq!(mesh.triangle_faces, source.triangle_faces);
        for (old, new) in source.vertices.iter().zip(&mesh.vertices) {
            assert_eq!(*new, [old[0], old[1] + delta, old[2]]);
        }
        assert_eq!(recipe, &drawer.moved(&cad_model::Motion::translation([0., delta, 0.])).unwrap());
        job.apply(&mut doc, parts).unwrap();
        assert_eq!(doc.bodies()[0], old[0]);
        assert_eq!(doc.bodies()[1], *recipe);
        assert_eq!(doc.history_depth(), before + 1);
        let id = doc.id_at(1).unwrap();
        for (old, new) in keys.iter().zip(doc.animation().keys(id)) {
            assert_eq!(new.pose.offset[1], old.pose.offset[1] - delta);
        }
        let exact = kernel.evaluate(recipe);
        let facts = &exact.as_ref().as_ref().unwrap().facts;
        assert!(facts.valid);
        assert!((facts.volume - volume).abs() < 1e-6);
        assert!(doc.undo());
        assert_eq!(doc.bodies(), old.as_slice());
        // A ready cache result is still subject to full stale-job checks.
        let job = Job::start_with_cached(&doc, params.clone(), "Open".into(), Engine::default(), &cache).unwrap();
        let (parts, _) = job.poll().unwrap().unwrap();
        let mut info = doc.body_info(id);
        info.name = "Renamed drawer".into();
        doc.set_body_info(id, info);
        assert!(job.apply(&mut doc, parts).is_err());
        assert_eq!(doc.bodies(), old.as_slice());
        let mut info = doc.body_info(id);
        info.name = "GRIDHAUS drawer 1".into();
        doc.set_body_info(id, info);

        // Missing exact source must use the ordinary worker path.
        let empty = crate::template_meshes::TemplateMeshes::default();
        assert!(gridhaus::cached_open(&params, &doc, &empty).is_none());
        let job = Job::start_with_cached(&doc, params, "Open".into(), Engine::default(), &empty).unwrap();
        let (parts, meshes) = finish(&job).unwrap();
        assert!(!meshes.is_empty());
        job.apply(&mut doc, parts).unwrap();
        assert_eq!(doc.bodies()[1], *recipe);
    }

    #[test]
    fn cached_open_respects_a_real_drawers_translation_precision() {
        // Actual valid geometry at this coordinate loses the intended
        // fractional shift beyond the existing weld precision (red probe).
        let y = 2e8;
        for engine in [Engine::Occt, Engine::Plop] {
            let mut doc = gridhaus::template();
            let id = doc.id_at(1).unwrap();
            let motion = cad_model::Motion::translation([0., y, 0.]);
            let drawer = doc.bodies()[1].moved(&motion).unwrap();
            let kernel = crate::engine_setting::Kernel::with_engine(engine);
            let source = kernel.evaluate(&drawer);
            let shape = source.as_ref().as_ref().unwrap();
            assert!(shape.facts.valid && shape.facts.volume > 0.);
            doc.modify(id, drawer.clone()).unwrap();
            let mut cache = crate::template_meshes::TemplateMeshes::default();
            cache.install(vec![(drawer.clone(), (*shape.mesh.mesh).clone())]);
            let mut params = Params::read(&doc);
            let opening = params.set_ui("open", 0.21).unwrap();
            let delta = -0.67 * params.value("depth").unwrap() * opening;
            let guarded = kernel.translated(&drawer, [0., delta, 0.]);
            assert!(guarded.unwrap_err().contains("Translation cannot preserve geometry"));
            assert!(gridhaus::cached_open(&params, &doc, &cache).is_none());
            // The usual background path makes the same refusal, and neither
            // body recipes nor history change after the rejected job.
            let before = doc.bodies().to_vec();
            let history = doc.history_depth();
            let job = Job::start_with_cached(&doc, params, "Open".into(), engine, &cache).unwrap();
            let error = match finish(&job) { Err(error) => error, Ok(_) => panic!("worker accepted unrepresentable drawer shift") };
            assert!(error.contains("Translation cannot preserve geometry"), "{error}");
            assert_eq!(doc.bodies(), before.as_slice());
            assert_eq!(doc.history_depth(), history);
        }
    }

    #[test]
    fn cached_pull_change_rebuilds_changed_drawer_and_keeps_verified_carcass() {
        let mut doc = gridhaus::template();
        let seed_kernel = crate::engine_setting::Kernel::default();
        let cache = prepared_cache(&doc, &seed_kernel);
        let old = doc.bodies().to_vec();
        let mut params = Params::read(&doc);
        params.set_ui("pull", 1.);
        let before = doc.history_depth();

        // Same operation, cold worker engine with and without verified source.
        let mut ordinary = gridhaus::template();
        let cold = crate::engine_setting::Kernel::default();
        gridhaus::rebuild(&params, &mut ordinary, &cold, "Pull").unwrap();
        let cold_count = cold.booleans();
        let mut optimized = gridhaus::template();
        let cached = crate::engine_setting::Kernel::default();
        gridhaus::rebuild_with_verified(&params, &mut optimized, &cached, "Pull", &old).unwrap();
        assert_eq!(ordinary.bodies(), optimized.bodies());
        assert_eq!(ordinary.animation(), optimized.animation());
        assert_eq!(ordinary.params(), optimized.params());
        assert!(cached.booleans() < cold_count && cached.booleans() > 0,
            "changed drawer must rebuild; booleans cold={cold_count}, cached={}", cached.booleans());
        assert_eq!(optimized.bodies()[0], old[0]);
        assert_ne!(optimized.bodies()[1], old[1]);

        // Exercise the same UI job entry point and retained mesh identity.
        let job = Job::start_with_cached(&doc, params.clone(), "Pull".into(), Engine::default(), &cache).unwrap();
        let (parts, prepared) = finish(&job).unwrap();
        assert_eq!(prepared.len(), 1);
        assert_eq!(prepared[0].0, optimized.bodies()[1]);
        job.apply(&mut doc, parts).unwrap();
        assert_eq!(doc.bodies(), optimized.bodies());
        assert_eq!(doc.history_depth(), before + 1);
        let result = seed_kernel.evaluate(&doc.bodies()[1]);
        let facts = &result.as_ref().as_ref().unwrap().facts;
        assert!(facts.valid && facts.volume > 0.);
        assert!(doc.undo());
        assert_eq!(doc.bodies(), old.as_slice());
        // A moved recipe with the same name is not the validated cached source.
        let id = doc.id_at(0).unwrap();
        let moved = doc.bodies()[0].moved(&cad_model::Motion::translation([1., 0., 0.])).unwrap();
        doc.modify(id, moved).unwrap();
        assert!(cache.cached(&doc.bodies()[0]).is_none());
        let repair = crate::engine_setting::Kernel::default();
        gridhaus::rebuild_with_verified(&params, &mut doc, &repair, "Pull", &old).unwrap();
        assert_eq!(repair.booleans(), cold_count, "changed carcass must also be validated");
    }

    #[test]
    fn background_change_is_one_undo_step() {
        let mut doc = gridhaus::template();
        let old = doc.bodies().to_vec();
        let mut params = Params::read(&doc);
        params.set_ui("open", 0.5);
        let job = Job::start(&doc, params, "Open drawer".into(), Engine::default()).unwrap();
        let (parts, meshes) = finish(&job).unwrap();
        assert!(!meshes.is_empty());
        job.apply(&mut doc, parts).unwrap();
        assert_ne!(doc.bodies(), old);
        assert!(doc.undo());
        assert_eq!(doc.bodies(), old);
    }

    #[test]
    fn resizing_drawer_count_preserves_unrelated_drawer_prefix_body() {
        let mut doc = gridhaus::template();
        let kernel = crate::engine_setting::Kernel::default();
        let mut two = Params::read(&doc);
        two.set_ui("height", 160.);
        two.set_ui("drawers", 2.);
        two.commit(&mut doc, &kernel, "Two drawers").unwrap();
        let second_drawer = doc.id_at(2).unwrap();
        let unrelated_body = Body::new([500., 0., 0.], [7.; 3]).unwrap();
        doc.add(unrelated_body.clone());
        let unrelated = doc.ids().last().unwrap();
        let mut info = doc.body_info(unrelated);
        info.name = "GRIDHAUS drawer prototype".into();
        info.layer = doc.add_layer("Unrelated prototypes");
        info.visible = false;
        doc.set_body_info(unrelated, info.clone());
        let key = cad_model::AnimationKey { time_ms: 1000, pose: cad_model::AnimationPose {
            offset: [1., 2., 3.], angles: [0.; 3],
        }};
        doc.animation_mut().set(unrelated, key).unwrap();
        let reference = format!("motion #{} slide 1 0 0 10", unrelated.number());
        let mut lines = doc.params().to_vec();
        lines.push(reference.clone());
        doc.set_params(lines);
        let before = doc.history_depth();
        let old_ids = doc.ids().collect::<Vec<_>>();
        let mut one = Params::read(&doc);
        one.set_ui("drawers", 1.);
        let job = Job::start(&doc, one, "One drawer".into(), Engine::default()).unwrap();
        let (parts, _) = finish(&job).unwrap();
        job.apply(&mut doc, parts).unwrap();
        let index = doc.index_of(unrelated).expect("independent named body must retain its own ID");
        assert_eq!(doc.bodies()[index], unrelated_body);
        assert_eq!(doc.body_info(unrelated), info);
        assert_eq!(doc.animation().keys(unrelated), &[key]);
        assert!(doc.params().contains(&reference));
        assert!(doc.index_of(second_drawer).is_none());
        assert_eq!(doc.history_depth(), before + 1);
        assert!(doc.undo());
        assert_eq!(doc.ids().collect::<Vec<_>>(), old_ids);
        assert_eq!(doc.body_info(unrelated), info);
        assert_eq!(doc.animation().keys(unrelated), &[key]);
    }

    #[test]
    fn reordered_three_drawer_background_reduction_round_trips_undo_and_redo() {
        let mut normal = gridhaus::template();
        let kernel = crate::engine_setting::Kernel::default();
        let mut three = Params::read(&normal);
        three.set_ui("height", 240.);
        three.set_ui("drawers", 3.);
        three.commit(&mut normal, &kernel, "Three drawers").unwrap();
        let drawing_order = [0, 1, 3, 2];
        let independent = Body::new([600., 0., 0.], [5.; 3]).unwrap();
        let mut bodies = drawing_order.iter().map(|&i| normal.bodies()[i].clone()).collect::<Vec<_>>();
        bodies.push(independent.clone());
        let mut doc = Document::from_bodies(bodies.clone());
        let ids = doc.ids().collect::<Vec<_>>();
        for (&source, &target) in drawing_order.iter().zip(&ids) {
            let source = normal.id_at(source).unwrap();
            doc.set_body_info(target, normal.body_info(source));
            for key in normal.animation().keys(source) {
                doc.animation_mut().set(target, *key).unwrap();
            }
        }
        let unrelated = ids[4];
        let mut info = doc.body_info(unrelated);
        info.name = "GRIDHAUS drawer prototype".into();
        info.layer = doc.add_layer("Independent");
        info.visible = false;
        doc.set_body_info(unrelated, info);
        doc.animation_mut().set(unrelated, cad_model::AnimationKey { time_ms: 1000,
            pose: cad_model::AnimationPose { offset: [1., 2., 3.], angles: [0.; 3] } }).unwrap();
        let reference = format!("motion #{} slide 1 0 0 10", unrelated.number());
        let mut lines = normal.params().to_vec();
        lines.push(reference.clone());
        doc.set_params(lines.clone());
        let original_info: Vec<_> = ids.iter().map(|&id| doc.body_info(id)).collect();
        let original_animation = doc.animation().clone();
        let mut one = Params::read(&doc);
        one.set_ui("drawers", 1.);
        let job = Job::start(&doc, one, "One drawer".into(), Engine::default()).unwrap();
        let (parts, _) = finish(&job).unwrap();
        job.apply(&mut doc, parts).unwrap();
        let after_ids = [ids[0], ids[1], unrelated];
        let after_bodies = doc.bodies().to_vec();
        let after_animation = doc.animation().clone();
        let after_params = doc.params().to_vec();
        assert_eq!(doc.ids().collect::<Vec<_>>(), after_ids);
        assert_eq!(doc.bodies()[2], independent);
        assert_eq!(doc.body_info(unrelated), original_info[4]);
        assert!(doc.params().contains(&reference));
        assert_eq!(doc.history_depth(), 1);
        assert!(doc.undo());
        assert_eq!(doc.ids().collect::<Vec<_>>(), ids);
        assert_eq!(doc.bodies(), bodies.as_slice());
        assert_eq!(ids.iter().map(|&id| doc.body_info(id)).collect::<Vec<_>>(), original_info);
        assert_eq!(doc.animation(), &original_animation);
        assert_eq!(doc.params(), lines.as_slice());
        assert!(doc.redo());
        assert_eq!(doc.ids().collect::<Vec<_>>(), after_ids);
        assert_eq!(doc.bodies(), after_bodies.as_slice());
        assert_eq!(doc.animation(), &after_animation);
        assert_eq!(doc.params(), after_params.as_slice());
    }

    #[test]
    fn missing_or_duplicate_canonical_slots_refuse_resize_without_edits() {
        let mut doc = gridhaus::template();
        let kernel = crate::engine_setting::Kernel::default();
        let mut requested = Params::read(&doc);
        requested.set_ui("open", 0.5);
        let initial = doc.bodies().to_vec();
        let drawer = doc.id_at(1).unwrap();
        let original_info = doc.body_info(drawer);
        let mut renamed = original_info.clone();
        renamed.name = "My drawer".into();
        doc.set_body_info(drawer, renamed);
        let before = doc.history_depth();
        assert!(Job::start(&doc, requested.clone(), "Open".into(), Engine::default()).is_err());
        assert!(requested.commit(&mut doc, &kernel, "Open").unwrap_err().contains("renamed"));
        assert_eq!(doc.bodies(), initial.as_slice());
        assert_eq!(doc.history_depth(), before);
        doc.set_body_info(drawer, original_info.clone());
        doc.add(Body::new([500.; 3], [5.; 3]).unwrap());
        let duplicate = doc.ids().last().unwrap();
        doc.set_body_info(duplicate, original_info);
        let before = doc.history_depth();
        let initial = doc.bodies().to_vec();
        assert!(Job::start(&doc, requested.clone(), "Open".into(), Engine::default()).is_err());
        assert!(Job::start_with_cached(&doc, requested.clone(), "Open".into(), Engine::default(), &crate::template_meshes::TemplateMeshes::default()).is_err());
        assert!(requested.commit(&mut doc, &kernel, "Open").unwrap_err().contains("duplicated"));
        assert_eq!(doc.bodies(), initial.as_slice());
        assert_eq!(doc.history_depth(), before);
    }

    #[test]
    fn stale_results_do_not_overwrite_edits() {
        let mut doc = gridhaus::template();
        let mut params = Params::read(&doc);
        params.set_ui("open", 0.5);
        let job = Job::start(&doc, params, "Open drawer".into(), Engine::default()).unwrap();
        let (parts, _) = finish(&job).unwrap();
        let id = doc.id_at(1).unwrap();
        let mut info = doc.body_info(id);
        info.name = "Renamed drawer".into();
        doc.set_body_info(id, info);
        assert!(job.apply(&mut doc, parts).is_err());
    }
}

/// Rebuild linked template steps in a worker and apply them as one undo step.
pub struct LinkedJob {
    before_bodies: Vec<Body>,
    before_ids: Vec<BodyId>,
    before_params: Vec<String>,
    lines: Vec<String>,
    name: String,
    receive: Receiver<Result<(Vec<(BodyId, Body)>, Prepared), String>>,
    #[cfg(test)]
    worker: Option<std::thread::JoinHandle<()>>,
}

impl LinkedJob {
    pub fn start(doc: &Document, mut params: Params, name: String, engine: Engine) -> Result<Self, String> {
        let ids: Vec<_> = doc.ids().collect();
        let snapshot = Document::from_bodies(doc.bodies().to_vec());
        let snapshot_ids: Vec<_> = snapshot.ids().collect();
        // Keep original document IDs (including links that may return with
        // Undo), but only rebuild live links in the compact worker snapshot.
        // A deleted ID can equal a different live body's new snapshot ID.
        let lines = params.lines();
        params.links.retain_mut(|link| {
            let Some(index) = ids.iter().position(|id| id.number() == link.body) else {
                return false;
            };
            link.body = snapshot_ids[index].number();
            true
        });
        let (send, receive) = mpsc::channel();
        let worker_ids = ids.clone();
        let _worker = std::thread::spawn(move || {
            let result = (|| {
                let kernel = crate::engine_setting::Kernel::with_engine(engine);
                let rebuilt = params.rebuilt(&snapshot, &kernel)?;
                let mut bodies = Vec::new();
                let mut meshes = Vec::new();
                for (id, body) in rebuilt {
                    let index = snapshot.index_of(id).ok_or("A linked body no longer exists")?;
                    let shape = kernel.evaluate(&body);
                    let shape = shape.as_ref().as_ref().map_err(Clone::clone)?;
                    meshes.push((body.clone(), (*shape.mesh.mesh).clone()));
                    bodies.push((worker_ids[index], body));
                }
                Ok((bodies, meshes))
            })();
            let _ = send.send(result);
        });
        Ok(Self {
            before_bodies: doc.bodies().to_vec(), before_ids: ids,
            before_params: doc.params().to_vec(), lines, name, receive,
            #[cfg(test)]
            worker: Some(_worker),
        })
    }

    /// Keep a real ready result queued for cancellation tests, but join the worker
    /// so the test executable cannot unload OCCT while a detached job is running.
    #[cfg(test)]
    pub fn queue_ready_result_for_test(&mut self) {
        let result = self.receive.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        self.worker.take().unwrap().join().unwrap();
        let (send, receive) = mpsc::channel();
        send.send(result).unwrap();
        self.receive = receive;
    }

    pub fn poll(&self) -> Option<Result<(Vec<(BodyId, Body)>, Prepared), String>> {
        match self.receive.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("Template build stopped.".into())),
        }
    }

    pub fn apply(self, doc: &mut Document, bodies: Vec<(BodyId, Body)>) -> Result<(), String> {
        if doc.bodies() != self.before_bodies || doc.params() != self.before_params
            || !doc.ids().eq(self.before_ids.iter().copied()) {
            return Err("The scene changed while the template was building. Try the change again.".into());
        }
        let before = doc.history_depth();
        doc.change_params(self.lines, bodies).map_err(str::to_owned)?;
        if doc.history_depth() > before { doc.name_last_step(&self.name); }
        Ok(())
    }
}

#[cfg(test)]
mod linked_tests {
    use super::*;
    use cad_model::Feature;
    use std::time::{Duration, Instant};

    fn scene() -> Document {
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [1.; 3]).unwrap());
        let dummy = doc.id_at(0).unwrap();
        let body = Body::extrude_rectangle([0.; 3], 20., 20., 8.).unwrap()
            .with_feature(Feature::Fillet {
                start: [20., 0., 0.], end: [20., 0., 8.], radius: 2.,
            }).unwrap();
        doc.add(body);
        assert!(doc.delete(dummy));
        let id = doc.id_at(0).unwrap();
        doc.set_params(vec![
            "value round 2".into(),
            format!("link round #{} step 0", id.number()),
        ]);
        doc
    }

    fn finish(job: &LinkedJob) -> (Vec<(BodyId, Body)>, Prepared) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(result) = job.poll() { return result.unwrap(); }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn linked_job_preserves_ids_and_undo() {
        let mut doc = scene();
        let old = doc.bodies().to_vec();
        let id = doc.id_at(0).unwrap();
        let mut params = Params::read(&doc);
        params.values[0].1 = 3.;
        let job = LinkedJob::start(&doc, params, "Round".into(), Engine::default()).unwrap();
        let (bodies, meshes) = finish(&job);
        assert_eq!(bodies[0].0, id);
        assert_eq!(meshes.len(), 1);
        job.apply(&mut doc, bodies).unwrap();
        assert_eq!(Params::read(&doc).value("round"), Some(3.));
        assert!(doc.undo());
        assert_eq!(doc.bodies(), old);
    }

    #[test]
    fn linked_job_ignores_deleted_part_without_losing_or_aliasing_its_link() {
        let scene = || {
            let base = |x| Body::extrude_rectangle([x, 0., 0.], 20., 20., 8.).unwrap()
                .with_feature(Feature::Fillet {
                    start: [x + 20., 0., 0.], end: [x + 20., 0., 8.], radius: 2.,
                }).unwrap();
            let mut doc = Document::from_bodies(vec![base(0.), base(30.)]);
            let gone = doc.id_at(0).unwrap();
            let live = doc.id_at(1).unwrap();
            doc.set_params(vec![
                "value removed_round 2".into(),
                "value live_round 2".into(),
                format!("link removed_round #{} step 0", gone.number()),
                format!("link live_round #{} step 0", live.number()),
            ]);
            assert!(doc.delete(gone));
            (doc, gone, live)
        };
        for engine in [Engine::Occt, Engine::Plop] {
            let kernel = crate::engine_setting::Kernel::with_engine(engine);
            let (mut doc, gone, live) = scene();
            let (mut sync, _, _) = scene();
            let original_params = doc.params().to_vec();
            let original_body = doc.bodies()[0].clone();
            let mut params = Params::read(&doc);
            params.values.iter_mut().find(|(name, _)| name == "live_round").unwrap().1 = 3.;
            params.commit(&mut sync, &kernel, "Round surviving part").unwrap();
            let job = LinkedJob::start(&doc, params.clone(), "Round surviving part".into(), engine).unwrap();
            let (bodies, meshes) = finish(&job);
            assert_eq!(bodies.len(), 1);
            assert_eq!(bodies[0].0, live);
            assert_eq!(meshes.len(), 1);
            let evaluated = kernel.evaluate(&bodies[0].1);
            let facts = &evaluated.as_ref().as_ref().unwrap().facts;
            assert!(facts.valid);
            assert_ne!(bodies[0].1, original_body);
            job.apply(&mut doc, bodies).unwrap();
            assert_eq!(doc.bodies(), sync.bodies());
            assert_eq!(doc.params(), sync.params());
            assert_eq!(doc.params(), params.lines());
            assert_eq!(doc.id_at(0), Some(live));
            assert_eq!(doc.history_depth(), 2, "delete then one parameter edit");

            let mut bytes = Vec::new();
            cad_io::encode(&doc, &mut bytes).unwrap();
            let reopened = cad_io::decode(std::str::from_utf8(&bytes).unwrap()).unwrap();
            let reopened_params = Params::read(&reopened);
            assert_eq!(reopened_params.links.len(), 1);
            assert_eq!(reopened_params.links[0].name, "live_round");
            assert_eq!(reopened_params.links[0].body, reopened.id_at(0).unwrap().number());

            assert!(doc.undo());
            assert_eq!(doc.params(), original_params);
            assert_eq!(doc.bodies(), &[original_body]);
            assert!(doc.undo());
            assert_eq!(doc.id_at(0), Some(gone));
            assert_eq!(doc.id_at(1), Some(live));
            assert_eq!(doc.params(), original_params);
            assert_eq!(Params::read(&doc).links, Params::read(&sync).links);
            assert!(doc.redo());
            assert!(doc.redo());
            assert_eq!(doc.bodies(), sync.bodies());
            assert_eq!(doc.params(), sync.params());
        }
    }

    #[test]
    fn linked_job_rejects_stale_scene() {
        let mut doc = scene();
        let mut params = Params::read(&doc);
        params.values[0].1 = 3.;
        let job = LinkedJob::start(&doc, params, "Round".into(), Engine::default()).unwrap();
        let (bodies, _) = finish(&job);
        doc.set_params(vec!["value changed 1".into()]);
        assert!(job.apply(&mut doc, bodies).is_err());
    }
}
