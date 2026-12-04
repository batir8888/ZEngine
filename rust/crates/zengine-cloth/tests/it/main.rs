//! Cloth simulations run over small scenes, as the engine runs them.

mod bones;
mod character;
mod collisions;
mod contacts;
mod mesh;
mod motion;

use zengine_assets::AssetDatabase;
use zengine_cloth::{ClothSystem, Environment};
use zengine_core::ObjectId;
use zengine_math::Vec3;
use zengine_scene::Scene;
use zengine_scene::components::Cloth;

pub const GRAVITY: Vec3 = Vec3::new(0.0, -9.81, 0.0);
/// Length of every segment of the test chains.
pub const SEGMENT: f32 = 0.2;

pub fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

/// A character object at the origin with one cloth over chains of bones.
pub struct Rig {
    pub scene: Scene,
    pub db: AssetDatabase,
    pub system: ClothSystem,
    pub character: ObjectId,
    /// The bones of each chain, the root first.
    pub chains: Vec<Vec<ObjectId>>,
    pub cloth: ObjectId,
    pub time: f32,
}

impl Rig {
    /// One chain of `bones` bones per entry of `roots` (positions at height 2), running along `along`.
    pub fn new(roots: &[Vec3], bones: usize, along: Vec3, settings: Cloth) -> Rig {
        let mut scene = Scene::new();
        let character = scene.create("Character", None);
        let chains: Vec<Vec<ObjectId>> = roots
            .iter()
            .enumerate()
            .map(|(c, &root)| {
                let mut parent = character;
                (0..bones)
                    .map(|b| {
                        let bone = scene.create(&format!("Bone{c}_{b}"), Some(parent));
                        scene.transform_mut(bone).local_position =
                            if b == 0 { root + v(0.0, 2.0, 0.0) } else { along * SEGMENT };
                        parent = bone;
                        bone
                    })
                    .collect()
            })
            .collect();
        let root_bones = chains.iter().map(|c| c[0]).collect();
        let cloth = scene.add(character, Cloth { root_bones, ..settings }).expect("cloth");
        Rig { scene, db: AssetDatabase::new(), system: ClothSystem::new(), character, chains, cloth, time: 0.0 }
    }

    /// One chain along +X from (0, 2, 0).
    pub fn chain(bones: usize, settings: Cloth) -> Rig {
        Rig::new(&[Vec3::ZERO], bones, v(1.0, 0.0, 0.0), settings)
    }

    pub fn frame(&mut self, dt: f32) {
        self.frame_with(dt, |_| {});
    }

    /// One frame as the engine runs it: bones restored, the frame's logic, the simulation.
    pub fn frame_with(&mut self, dt: f32, logic: impl FnOnce(&mut Scene)) {
        self.system.restore(&mut self.scene);
        logic(&mut self.scene);
        self.time += dt;
        let env = Environment { gravity: GRAVITY, wind: &[], time: self.time, camera: None };
        self.system.update(&mut self.db, &mut self.scene, &env, dt);
    }

    pub fn run(&mut self, seconds: f32, fps: f32) {
        for _ in 0..(seconds * fps).round() as usize {
            self.frame(1.0 / fps);
        }
    }

    pub fn settings(&mut self) -> &mut Cloth {
        self.scene.get_as_mut::<Cloth>(self.cloth).expect("cloth")
    }

    /// World positions of the bones of chain `c`.
    pub fn bones(&self, c: usize) -> Vec<Vec3> {
        self.chains[c].iter().map(|&b| self.scene.position(b)).collect()
    }

    /// The particles as drawn last.
    pub fn particles(&self) -> Vec<Vec3> {
        self.system.debug(&self.scene, self.cloth).expect("running").particles.iter().map(|p| p.position).collect()
    }

    pub fn move_character(scene: &mut Scene, character: ObjectId, to: Vec3) {
        scene.transform_mut(character).local_position = to;
    }
}

/// Settings of a limp chain: nothing holds its angles.
pub fn limp() -> Cloth {
    Cloth { restoration: 0.0, damping: 0.3, ..Cloth::default() }
}

pub fn assert_near(a: Vec3, b: Vec3, tolerance: f32, what: &str) {
    assert!((a - b).length() <= tolerance, "{what}: {a:?} is not within {tolerance} of {b:?}");
}
