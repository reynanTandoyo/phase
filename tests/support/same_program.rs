//! A test program that is only made of bytes, and the unit that runs it, for the
//! tests of a program that is still the same (T-403).

use phase::select::rust_run::{CargoOutputs, UnitInputs};
use phase::select::store::ProgramPass;
use phase::select::trace::Observation;
use phase::select::{FileUniverse, UnitCommand};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};
use tempfile::TempDir;

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    bytes[at..at + value.len()].copy_from_slice(value);
}

/// A 64-bit Windows program with one section: 8 bytes of code, a debug entry for a
/// `.pdb` file and the names of the libraries it is linked with. `link` is what the
/// linker makes new each time.
pub fn windows_program(link: u8, code: u8, libraries: &[&str]) -> Vec<u8> {
    // The section stands at 0x200 in the file and at 0x1000 in memory.
    let address = |place: u32| (place - 0x200 + 0x1000).to_le_bytes();
    let mut file = vec![0; 0x600];
    put(&mut file, 0, b"MZ");
    put(&mut file, 0x3c, &[0x80]);
    put(&mut file, 0x80, b"PE\0\0");
    put(&mut file, 0x86, &[1]);
    put(&mut file, 0x88, &[link; 4]);
    put(&mut file, 0x94, &240_u16.to_le_bytes());
    put(&mut file, 0x98, &0x20b_u16.to_le_bytes());
    put(&mut file, 0x104, &[16]);
    put(&mut file, 0x194, &0x1000_u32.to_le_bytes());
    put(&mut file, 0x198, &0x400_u32.to_le_bytes());
    put(&mut file, 0x19c, &0x200_u32.to_le_bytes());

    put(&mut file, 0x200, &[code; 8]);
    put(&mut file, 0x138, &address(0x220));
    put(&mut file, 0x13c, &[28]);
    put(&mut file, 0x224, &[link; 4]);
    put(&mut file, 0x22c, &[2]);
    put(&mut file, 0x230, &[40]);
    put(&mut file, 0x238, &0x240_u32.to_le_bytes());
    put(&mut file, 0x240, b"RSDS");
    put(&mut file, 0x244, &[link; 16]);
    put(&mut file, 0x258, b"program.pdb");

    if !libraries.is_empty() {
        put(&mut file, 0x110, &address(0x280));
        put(&mut file, 0x114, &[40]);
    }
    for (index, name) in (0_u32..).zip(libraries) {
        let name_at = 0x400 + 32 * index;
        put(&mut file, 0x28c + 20 * index as usize, &address(name_at));
        put(&mut file, name_at as usize, name.as_bytes());
    }
    file
}

/// A unit in a repository without a build of its own: its program is `unit.exe`, and
/// the build has the folder `libs` in front of the library search path.
pub struct Unit {
    pub dir: TempDir,
    pub universe: FileUniverse,
    pub inputs: UnitInputs,
    pub command: UnitCommand,
}

impl Unit {
    pub fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        for folder in ["package", "libs", "out"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let executable = root.join("out").join("unit.exe");
        let inputs = UnitInputs {
            executable: Some(executable.clone()),
            library_dirs: vec![root.join("libs")],
            ..UnitInputs::default()
        };
        let command = UnitCommand {
            command: format!("\"{}\" --exact one", executable.display()),
            cwd: root.join("package"),
            report: None,
            env: vec![("CARGO_PKG_VERSION".into(), "1.0.0".into())],
        };
        let unit = Self {
            dir,
            universe: FileUniverse::default(),
            inputs,
            command,
        };
        unit.set_program(&windows_program(1, 7, &[]));
        unit
    }

    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn set_program(&self, content: &[u8]) {
        self.write("out/unit.exe", content);
    }

    /// Writes a file and gives it a new time, also within one tick of the clock.
    pub fn write(&self, path: &str, content: &[u8]) {
        let path = self.root().join(path);
        let before = fs::metadata(&path).and_then(|meta| meta.modified());
        fs::write(&path, content).unwrap();
        let time = before.map_or_else(|_| SystemTime::now(), |time| time + Duration::from_secs(1));
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(time).unwrap();
    }

    /// The pass of a run that observed `ran`, each with its digest in the record.
    pub fn pass(&self, ran: &[(Observation, &str)]) -> Option<ProgramPass> {
        let recorded: BTreeMap<Observation, String> = ran
            .iter()
            .map(|(observation, digest)| (observation.clone(), digest.to_string()))
            .collect();
        let ran = recorded.keys().cloned().collect();
        let outputs = CargoOutputs::new(self.root(), &[], &self.universe, &[]);
        outputs.program_pass(&self.inputs, &self.command, &ran, &recorded, &[])
    }

    /// Whether the unit would run the same again, for programs read ahead before
    /// `change`.
    pub fn is_same_after(&self, pass: &ProgramPass, change: impl FnOnce()) -> bool {
        let outputs = CargoOutputs::new(self.root(), &[], &self.universe, &[]);
        let missing = self.root().join("out/missing.exe");
        outputs.read_ahead(self.inputs.executable.iter().chain([&missing]));
        change();
        let left = outputs.still_same(pass, &self.inputs, &self.command);
        left.is_some()
    }

    /// What is left to compare of `pass`, by the path of each observation.
    pub fn left(&self, pass: &ProgramPass) -> Option<Vec<String>> {
        let outputs = CargoOutputs::new(self.root(), &[], &self.universe, &[]);
        let left = outputs.still_same(pass, &self.inputs, &self.command)?;
        Some(left.keys().map(|it| it.path().to_string()).collect())
    }

    pub fn is_same(&self, pass: &ProgramPass) -> bool {
        self.left(pass).is_some()
    }
}

pub fn read(path: &str) -> Observation {
    Observation::Read(path.to_string())
}
