//! Saved, non-destructive animation tracks, independent of the geometry history.
use crate::{BodyId, Point};
use std::collections::HashMap;

pub const MAX_TIME_MS: u32 = 600_000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AnimationPose {
    pub offset: Point,
    pub angles: Point,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimationKey {
    pub time_ms: u32,
    pub pose: AnimationPose,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Animation {
    tracks: HashMap<BodyId, Vec<AnimationKey>>,
}

impl Animation {
    pub fn keys(&self, id: BodyId) -> &[AnimationKey] {
        self.tracks.get(&id).map_or(&[], Vec::as_slice)
    }

    pub fn set(&mut self, id: BodyId, key: AnimationKey) -> Result<(), &'static str> {
        if key.time_ms > MAX_TIME_MS {
            return Err("A keyframe must be within the first ten minutes");
        }
        if !key
            .pose
            .offset
            .into_iter()
            .chain(key.pose.angles)
            .all(f64::is_finite)
        {
            return Err("A keyframe needs finite coordinates and angles");
        }
        let track = self.tracks.entry(id).or_default();
        match track.binary_search_by_key(&key.time_ms, |key| key.time_ms) {
            Ok(index) => track[index] = key,
            Err(index) => track.insert(index, key),
        }
        Ok(())
    }

    pub fn remove(&mut self, id: BodyId, time_ms: u32) {
        if let Some(track) = self.tracks.get_mut(&id) {
            if let Ok(index) = track.binary_search_by_key(&time_ms, |key| key.time_ms) {
                track.remove(index);
            }
            if track.is_empty() {
                self.tracks.remove(&id);
            }
        }
    }
}
