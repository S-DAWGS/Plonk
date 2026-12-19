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
                let kernel = cad_occt::OcctKernel::with_engine(engine);
                gridhaus::rebuild(&requested, &mut copy, &kernel, "Build drawer cell")?;
                let mut parts = Vec::new();
                let mut meshes = Vec::new();
                for (id, body) in copy.ids().zip(copy.bodies()) {
                    let name = copy.body_info(id).name;
                    if name == "GRIDHAUS carcass" || name.starts_with("GRIDHAUS drawer ") {
                        if !originals.contains(body) {
                            let shape = kernel.evaluate(body);
                            let shape = shape.as_ref().as_ref().map_err(Clone::clone)?;
                            meshes.push((body.clone(), (*shape.mesh.mesh).clone()));
                        }
                        parts.push((name, body.clone(), copy.animation().keys(id).to_vec()));
                    }
                }
                Ok((parts, meshes))
            })();
            let _ = send.send(result);
        });
        Ok(Self {
            before_bodies: doc.bodies().to_vec(), before_ids: doc.ids().collect(),
            before_params: doc.params().to_vec(), before_animation: doc.animation().clone(),
            before_names: doc.ids().map(|id| doc.body_info(id).name).collect(),
            params, name, receive,
        })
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
        let ids: Vec<_> = doc.ids().filter(|&id| {
            let name = doc.body_info(id).name;
            name == "GRIDHAUS carcass" || name.starts_with("GRIDHAUS drawer ")
        }).collect();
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
