//! Prepare template meshes away from the window thread. Exact solids remain in
//! the normal kernel and are evaluated on demand for editing and export.
use cad_model::{Body, Document, Mesh};
use cad_plop::{Engine, Plop};
use std::rc::Rc;

pub type Prepared = Vec<(Body, Mesh)>;

pub type PreparedScene = (Document, Prepared);

pub fn prepare_scene(path: &std::path::Path, engine: Engine) -> Result<PreparedScene, String> {
    let (doc, _) = crate::document_save::open_scene(path)?;
    let kernel = crate::engine_setting::Kernel::with_engine(engine);
    let meshes = doc.bodies().iter().map(|body| {
        let shape = kernel.evaluate(body);
        let shape = shape.as_ref().as_ref().map_err(Clone::clone)?;
        Ok((body.clone(), (*shape.mesh.mesh).clone()))
    }).collect::<Result<Prepared, String>>()?;
    Ok((doc, meshes))
}

#[cfg(test)]
fn prepare(path: &std::path::Path, engine: Engine) -> Result<Prepared, String> {
    prepare_scene(path, engine).map(|(_, meshes)| meshes)
}

#[derive(Default)]
pub struct TemplateMeshes(Vec<(Body, Rc<Mesh>)>);

impl TemplateMeshes {
    pub fn install(&mut self, prepared: Prepared) {
        self.0 = prepared.into_iter().map(|(body, mesh)| (body, Rc::new(mesh))).collect();
    }

    pub fn extend(&mut self, prepared: Prepared) {
        for (body, mesh) in prepared {
            if !self.0.iter().any(|(old, _)| old == &body) {
                self.0.push((body, Rc::new(mesh)));
            }
        }
        // Bound retained meshes when experimenting with many sizes.
        if self.0.len() > 32 {
            self.0.drain(..self.0.len() - 32);
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn with_kernel<'a>(&'a self, kernel: &'a crate::engine_setting::Kernel) -> Preview<'a> {
        Preview { meshes: self, kernel }
    }
}

pub struct Preview<'a> {
    meshes: &'a TemplateMeshes,
    kernel: &'a crate::engine_setting::Kernel,
}

impl Plop for Preview<'_> {
    fn mesh(&self, body: &Body) -> Result<Rc<Mesh>, String> {
        if let Some((_, mesh)) = self.meshes.0.iter().find(|(original, _)| original == body) {
            return Ok(mesh.clone());
        }
        self.kernel.mesh(body)
    }

    fn facts(&self, body: &Body) -> Result<cad_plop::Facts, String> {
        self.kernel.facts(body)
    }

    fn edges(&self, body: &Body) -> Result<Vec<cad_plop::Edge>, String> {
        self.kernel.edges(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn measure_template_preload() {
        use std::time::Instant;
        let path = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../templates/gridhaus-drawer.cadscene"));
        let start = Instant::now();
        let worker = std::thread::spawn(move || prepare(&path, Engine::default()));
        let dispatch = start.elapsed();
        let prepared = worker.join().unwrap().unwrap();
        let complete = start.elapsed();
        let body = prepared[0].0.clone();
        let mut meshes = TemplateMeshes::default();
        meshes.install(prepared);
        let kernel = crate::engine_setting::Kernel::default();
        let preview = meshes.with_kernel(&kernel);
        let start = Instant::now();
        for _ in 0..1000 {
            std::hint::black_box(preview.mesh(&body).unwrap());
        }
        eprintln!("dispatch_ms={:.3} ready_ms={:.3} cached_lookup_ms={:.4}",
            dispatch.as_secs_f64()*1000., complete.as_secs_f64()*1000.,
            start.elapsed().as_secs_f64());
    }

    #[test]
    fn prepared_scene_and_meshes_share_one_file_snapshot() {
        let path = std::env::temp_dir().join(format!("plonk-prepared-{}.cadscene", std::process::id()));
        let mut doc = Document::default();
        doc.add(Body::new([0.; 3], [10.; 3]).unwrap());
        let mut bytes = Vec::new();
        cad_io::encode(&doc, &mut bytes).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let (prepared, meshes) = prepare_scene(&path, Engine::default()).unwrap();
        std::fs::write(&path, "changed after preparation").unwrap();
        assert_eq!(prepared.bodies(), doc.bodies());
        assert_eq!(meshes[0].0, prepared.bodies()[0]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn prepared_meshes_are_shared_and_edits_fall_back() {
        let path = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../templates/gridhaus-drawer.cadscene"));
        let prepared = prepare(path, Engine::default()).unwrap();
        let body = prepared[0].0.clone();
        let mut meshes = TemplateMeshes::default();
        meshes.install(prepared);
        let kernel = crate::engine_setting::Kernel::default();
        let preview = meshes.with_kernel(&kernel);
        let a = preview.mesh(&body).unwrap();
        let b = preview.mesh(&body).unwrap();
        assert!(Rc::ptr_eq(&a, &b));
        assert_eq!(kernel.cached_shapes(), 0);
        let moved = body.moved(&cad_model::Motion::translation([1., 0., 0.])).unwrap();
        assert!(preview.mesh(&moved).is_ok());
        assert!(kernel.cached_shapes() > 0);
    }
}
