//! A machine's settings while the user edits them, as the manager saves
//! them: the configuration, the storage list with what makes each entry,
//! and the account automatic setup creates; with what each operating
//! system's preset allows.
use crate::app::App;
use serde::Deserialize;
use std::{collections::BTreeSet, path::PathBuf};
use thufur_manager::{
    Request,
    config::{self, Architecture, Config, Firmware, Guest},
    storage::{DiskEntry, DiskSource, ImageSource, setup::Setup},
};

pub const GUESTS: [Guest; 4] = [
    Guest::Windows,
    Guest::Linux,
    Guest::BlackBerry10,
    Guest::Other,
];

/// What the manager allows a new machine of one operating system, and the
/// machine it starts from, which Other has none of.
#[derive(Clone, Deserialize)]
pub struct Preset {
    pub config: Option<Config>,
    pub memory_min: u32,
    pub memory_max: u32,
    pub cpu_max: u32,
    pub disk_min_mib: u32,
    pub disk_max_mib: u32,
    pub disk_default_mib: Option<u32>,
    graphics_max: GraphicsMax,
    pub graphics_step: u32,
    pub port_mapping_max: usize,
    pub bridge_interfaces: Vec<String>,
}

#[derive(Clone, Deserialize)]
struct GraphicsMax {
    svga2: u32,
    svga3: u32,
}

impl Preset {
    pub fn graphics_max(&self, svga3: bool) -> u32 {
        if svga3 {
            self.graphics_max.svga3
        } else {
            self.graphics_max.svga2
        }
    }
}

/// Each operating system's preset, in the order of [`GUESTS`].
pub struct Presets(Vec<Preset>);

impl Presets {
    pub async fn load(app: &App) -> Result<Self, String> {
        let mut presets = Vec::new();
        for guest in GUESTS {
            let answer = app.ask(Request::Preset { guest }).await?;
            presets.push(serde_json::from_value(answer).map_err(|e| e.to_string())?);
        }
        Ok(Self(presets))
    }

    pub fn get(&self, guest: Guest) -> &Preset {
        &self.0[GUESTS.iter().position(|&each| each == guest).unwrap()]
    }

    /// The machine a new one of `guest` starts from: Other, which has no
    /// preset machine, starts from Windows's.
    pub fn config(&self, guest: Guest) -> Config {
        let mut config = (self.get(guest).config.clone())
            .or_else(|| self.get(Guest::Windows).config.clone())
            .expect("Windows has a preset machine");
        config.guest.kind = guest;
        config
    }
}

/// The files chosen to import, sorted as the manager reads them.
#[derive(Deserialize)]
pub struct Selection {
    pub disks: Vec<usize>,
    pub images: Vec<Selected>,
    pub floppies: Vec<Selected>,
}

#[derive(Deserialize)]
pub struct Selected {
    pub index: usize,
    pub name: String,
    #[serde(default)]
    pub system: Option<System>,
}

/// What an installation disc installs, as far as it tells.
#[derive(Clone, Deserialize)]
pub struct System {
    #[serde(default)]
    pub guest: Option<Guest>,
    pub architectures: Vec<Architecture>,
}

#[derive(Clone)]
pub enum Source {
    Keep,
    Import(PathBuf),
    /// A new disk, of this many MiB.
    New(u32),
    /// The machine's disk, grown to this many MiB.
    Resize(u32),
}

/// One entry of the storage list, by its path in the package.
#[derive(Clone)]
pub struct Medium {
    pub entry: String,
    pub source: Source,
}

impl Medium {
    pub fn kind(&self) -> Option<config::Medium<'_>> {
        config::Medium::of(&self.entry)
    }

    pub fn is_disk(&self) -> bool {
        matches!(self.kind(), Some(config::Medium::Disk(_)))
    }

    pub fn name(&self) -> &str {
        self.kind().map_or(&self.entry, config::Medium::name)
    }

    pub fn size(&self) -> Option<u32> {
        match self.source {
            Source::New(size) | Source::Resize(size) => Some(size),
            _ => None,
        }
    }
}

/// The account Windows Setup creates.
#[derive(Clone)]
pub struct Account {
    pub enabled: bool,
    pub name: String,
    pub password: String,
}

/// The longest password Windows takes for a local account.
pub const PASSWORD_LIMIT: usize = 127;

impl Account {
    /// A name Windows takes for a new local account: 1–20 characters, not
    /// only dots and spaces, none Windows forbids, and not a built-in
    /// account's.
    pub fn valid_name(name: &str) -> bool {
        let count = name.chars().count();
        (1..=20).contains(&count)
            && !name.chars().all(|c| c == '.' || c == ' ')
            && !name
                .chars()
                .any(|c| c.is_control() || "\"/\\[]:;|=,+*?<>@".contains(c))
            && ![
                "administrator",
                "guest",
                "defaultaccount",
                "wdagutilityaccount",
            ]
            .contains(&name.to_lowercase().as_str())
    }

    pub fn valid(&self) -> bool {
        Self::valid_name(&self.name) && self.password.chars().count() <= PASSWORD_LIMIT
    }
}

#[derive(Clone)]
pub struct Draft {
    pub config: Config,
    /// The storage list in boot order.
    pub media: Vec<Medium>,
    /// The entries the machine has, whose removal sends a file to the
    /// trash once saved.
    pub saved: BTreeSet<String>,
    pub account: Account,
    pub creating: bool,
}

impl Draft {
    /// `config` as the editor opens it: a new machine has no name of its
    /// own yet and makes each disk it names, of `disk_size` MiB.
    pub fn new(mut config: Config, creating: bool, disk_size: Option<u32>) -> Self {
        let media = (config.storage.media.iter())
            .map(|entry| {
                let disk = matches!(config::Medium::of(entry), Some(config::Medium::Disk(_)));
                Medium {
                    entry: entry.clone(),
                    source: match disk_size {
                        Some(size) if creating && disk => Source::New(size),
                        _ => Source::Keep,
                    },
                }
            })
            .collect();
        let saved = if creating {
            BTreeSet::new()
        } else {
            config.storage.media.iter().cloned().collect()
        };
        if creating {
            config.name.clear();
        }
        let user = gtk::glib::user_name().to_string_lossy().into_owned();
        Self {
            config,
            media,
            saved,
            account: Account {
                enabled: true,
                name: if Account::valid_name(&user) {
                    user
                } else {
                    String::new()
                },
                password: String::new(),
            },
            creating,
        }
    }

    pub fn disks(&self) -> impl Iterator<Item = &Medium> {
        self.media.iter().filter(|medium| medium.is_disk())
    }

    pub fn has_new_disk(&self) -> bool {
        self.disks()
            .any(|disk| matches!(disk.source, Source::New(_)))
    }

    /// Whether Windows Setup takes the account: only Windows installing on
    /// a new disk, since a machine whose disks are all imported has a
    /// system already, which would never take the answer disk or eject it.
    pub fn uses_account(&self) -> bool {
        self.creating
            && self.config.guest.kind == Guest::Windows
            && self.has_new_disk()
            && self.account.enabled
    }

    pub fn disk_limit(&self) -> usize {
        self.config.hardware.chipset.disks()
    }

    /// Whether the machine has a floppy drive: an x86 PC that boots from
    /// BIOS.
    pub fn takes_floppies(&self) -> bool {
        self.config.hardware.architecture != Architecture::Aarch64
            && self.config.boot.firmware == Firmware::Bios
    }

    pub fn can_save(&self, preset: &Preset) -> bool {
        let sizes = preset.disk_min_mib..=preset.disk_max_mib;
        self.disks()
            .all(|disk| disk.size().is_none_or(|size| sizes.contains(&size)))
            && (!self.uses_account() || self.account.valid())
    }

    /// The name it saves with: the operating system's when left empty.
    pub fn name(&self) -> String {
        let name = self.config.name.trim();
        if name.is_empty() {
            crate::model::guest(self.config.guest.kind).into()
        } else {
            name.into()
        }
    }

    /// Adds a disk named after `file`, or a new one of `size` MiB, with a
    /// name no other disk has. The name is the package's first disk's in
    /// any language, so a machine's files read the same wherever it opens.
    pub fn add_disk(&mut self, file: Option<PathBuf>, size: u32) {
        let base = (file.as_deref())
            .and_then(|file| file.file_stem())
            .map_or("Disk".into(), |stem| stem.to_string_lossy().into_owned());
        let taken: BTreeSet<String> = self.disks().map(|disk| disk.entry.to_lowercase()).collect();
        let mut name = format!("{base}.qcow2");
        let mut number = 2;
        while taken.contains(&format!("disks/{name}").to_lowercase()) {
            name = format!("{base} {number}.qcow2");
            number += 1;
        }
        self.media.push(Medium {
            entry: format!("Disks/{name}"),
            source: match file {
                Some(file) => Source::Import(file),
                None => Source::New(size),
            },
        });
    }

    /// Adds the chosen `files` as `selection` sorts them, the `disks` among
    /// them as disks up to the chipset's limit; false when some did not
    /// fit.
    pub fn add(
        &mut self,
        files: &[PathBuf],
        disks: &[usize],
        images: &[Selected],
        floppies: &[Selected],
    ) -> bool {
        let mut fits = true;
        for &disk in disks {
            if self.disks().count() < self.disk_limit() {
                self.add_disk(Some(files[disk].clone()), 0);
            } else {
                fits = false;
            }
        }
        let named = (images.iter().map(|image| (config::bundle::IMAGES, image))).chain(
            floppies
                .iter()
                .map(|floppy| (config::bundle::FLOPPIES, floppy)),
        );
        for (folder, selected) in named {
            self.media.push(Medium {
                entry: format!("{folder}/{}", selected.name),
                source: Source::Import(files[selected.index].clone()),
            });
        }
        fits
    }

    /// The names of the optical images and of the floppy images it holds.
    pub fn image_names(&self) -> (Vec<String>, Vec<String>) {
        let names = |optical: bool| {
            (self.media.iter())
                .filter_map(|medium| match medium.kind()? {
                    config::Medium::Optical(name) if optical => Some(name.to_owned()),
                    config::Medium::Floppy(name) if !optical => Some(name.to_owned()),
                    _ => None,
                })
                .collect()
        };
        (names(true), names(false))
    }

    pub fn request(&self) -> Request {
        let mut config = self.config.clone();
        config.name = self.name();
        config.storage.media = self
            .media
            .iter()
            .map(|medium| medium.entry.clone())
            .collect();
        let images = |optical: bool| {
            (self.media.iter())
                .filter_map(|medium| {
                    let name = match medium.kind()? {
                        config::Medium::Optical(name) if optical => name,
                        config::Medium::Floppy(name) if !optical => name,
                        _ => return None,
                    };
                    Some(ImageSource {
                        name: name.into(),
                        path: match &medium.source {
                            Source::Import(path) => Some(path.clone()),
                            _ => None,
                        },
                    })
                })
                .collect()
        };
        let disks = (self.disks())
            .map(|disk| DiskEntry {
                name: disk.entry.clone(),
                disk: match &disk.source {
                    Source::Keep => None,
                    Source::Import(path) => Some(DiskSource::Import { path: path.clone() }),
                    &Source::New(size_mib) => Some(DiskSource::New { size_mib }),
                    &Source::Resize(size_mib) => Some(DiskSource::Resize { size_mib }),
                },
            })
            .collect();
        if self.creating {
            Request::Create {
                config,
                images: images(true),
                floppies: images(false),
                disks,
                setup: self.uses_account().then(|| Setup {
                    account: self.account.name.clone(),
                    password: self.account.password.clone(),
                }),
            }
        } else {
            Request::Update {
                config,
                images: images(true),
                floppies: images(false),
                disks,
            }
        }
    }
}
