//! Where each target distro of PLAN § 3.4 publishes its metadata. Only repositories that are
//! enabled on a default install are read.

/// One rpm-md repository: the directory that holds `repodata/`.
pub struct RpmRepo {
    /// Short name for the table's revision line.
    pub name: &'static str,
    pub url: String,
}

/// One apt suite of one mirror.
pub struct DebRepo {
    pub mirror: &'static str,
    pub suite: String,
    pub components: &'static [&'static str],
    /// Debian publishes Contents per component, Ubuntu one for the whole suite.
    pub contents_per_component: bool,
}

type Arch = &'static str;

pub enum Source {
    Rpm(Box<dyn Fn(Arch) -> Vec<RpmRepo>>),
    Deb(Box<dyn Fn(Arch) -> Vec<DebRepo>>),
}

pub struct Distro {
    pub id: &'static str,
    /// rpm spelling.
    pub arches: &'static [Arch],
    pub source: Source,
}

const TWO: &[Arch] = &["x86_64", "aarch64"];
const THREE: &[Arch] = &["x86_64", "aarch64", "riscv64"];

fn repo(name: &'static str, url: String) -> RpmRepo {
    RpmRepo { name, url }
}

fn rocky(id: &'static str, version: u8, arches: &'static [Arch]) -> Distro {
    let url = "https://dl.rockylinux.org/pub/rocky";
    Distro {
        id,
        arches,
        source: Source::Rpm(Box::new(move |arch| {
            ["BaseOS", "AppStream"]
                .map(|r| repo(r, format!("{url}/{version}/{r}/{arch}/os")))
                .into()
        })),
    }
}

fn fedora(id: &'static str, version: u8) -> Distro {
    let url = "https://dl.fedoraproject.org/pub/fedora/linux";
    Distro {
        id,
        arches: TWO,
        source: Source::Rpm(Box::new(move |arch| {
            vec![
                repo(
                    "release",
                    format!("{url}/releases/{version}/Everything/{arch}/os"),
                ),
                repo(
                    "updates",
                    format!("{url}/updates/{version}/Everything/{arch}"),
                ),
            ]
        })),
    }
}

const SUSE: &str = "https://download.opensuse.org";

fn leap_15_6() -> Distro {
    Distro {
        id: "leap-15.6",
        arches: TWO,
        // These repositories hold every architecture together.
        source: Source::Rpm(Box::new(|_| {
            vec![
                repo("oss", format!("{SUSE}/distribution/leap/15.6/repo/oss")),
                repo("update-oss", format!("{SUSE}/update/leap/15.6/oss")),
                repo("update-sle", format!("{SUSE}/update/leap/15.6/sle")),
                repo(
                    "update-backports",
                    format!("{SUSE}/update/leap/15.6/backports"),
                ),
            ]
        })),
    }
}

fn leap_16_0() -> Distro {
    Distro {
        id: "leap-16.0",
        arches: TWO,
        // Updates land in the same repository.
        source: Source::Rpm(Box::new(|arch| {
            vec![repo(
                "oss",
                format!("{SUSE}/distribution/leap/16.0/repo/oss/{arch}"),
            )]
        })),
    }
}

fn tumbleweed() -> Distro {
    Distro {
        id: "tumbleweed",
        arches: THREE,
        source: Source::Rpm(Box::new(|arch| match arch {
            "x86_64" => vec![
                repo("oss", format!("{SUSE}/tumbleweed/repo/oss")),
                repo("update", format!("{SUSE}/update/tumbleweed")),
            ],
            "aarch64" => vec![repo(
                "ports-oss",
                format!("{SUSE}/ports/aarch64/tumbleweed/repo/oss"),
            )],
            _ => vec![repo(
                "ports-oss",
                format!("{SUSE}/ports/riscv/tumbleweed/repo/oss"),
            )],
        })),
    }
}

fn debian(id: &'static str, suite: &'static str, arches: &'static [Arch]) -> Distro {
    Distro {
        id,
        arches,
        source: Source::Deb(Box::new(move |_| {
            [
                ("https://deb.debian.org/debian", suite.to_owned()),
                ("https://deb.debian.org/debian", format!("{suite}-updates")),
                (
                    "https://deb.debian.org/debian-security",
                    format!("{suite}-security"),
                ),
            ]
            .map(|(mirror, suite)| DebRepo {
                mirror,
                suite,
                components: &["main"],
                contents_per_component: true,
            })
            .into()
        })),
    }
}

fn ubuntu(id: &'static str, suite: &'static str, arches: &'static [Arch]) -> Distro {
    Distro {
        id,
        arches,
        source: Source::Deb(Box::new(move |arch| {
            let mirror = if arch == "x86_64" {
                "https://archive.ubuntu.com/ubuntu"
            } else {
                "https://ports.ubuntu.com/ubuntu-ports"
            };
            // Security fixes are published to -updates as well.
            [suite.to_owned(), format!("{suite}-updates")]
                .map(|suite| DebRepo {
                    mirror,
                    suite,
                    components: &["main", "universe"],
                    contents_per_component: false,
                })
                .into()
        })),
    }
}

pub fn all() -> Vec<Distro> {
    vec![
        rocky("rocky-8", 8, TWO),
        rocky("rocky-9", 9, TWO),
        rocky("rocky-10", 10, THREE),
        leap_15_6(),
        leap_16_0(),
        tumbleweed(),
        fedora("fedora-43", 43),
        fedora("fedora-44", 44),
        debian("debian-12", "bookworm", TWO),
        debian("debian-13", "trixie", THREE),
        ubuntu("ubuntu-22.04", "jammy", THREE),
        ubuntu("ubuntu-24.04", "noble", THREE),
        ubuntu("ubuntu-26.04", "resolute", THREE),
    ]
}
