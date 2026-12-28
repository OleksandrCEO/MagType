//! The speech models: what they are, where they lie on the disk, how to download them.
//!
//! Every file is pinned to a commit of its repository and checked against its sha256 after the download, so what runs
//! is exactly what was measured. Sizes and hashes are from the Hugging Face Hub, the same as in magscribe.
//!
//! TinyASR comes with the program: MAGTYPE_TINYASR_DIR names its folder during the build.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use aws_lc_rs::digest::{Context, SHA256};

use crate::config;

pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    pub bytes: u64,
    /// None: the model comes with the program (TinyASR)
    pub file: Option<ModelFile>,
}

pub struct ModelFile {
    pub name: &'static str,
    pub sha256: &'static str,
    /// Repository and commit on the Hub. None: there is no public link, the file is only found on the disk
    pub hub: Option<(&'static str, &'static str)>,
    /// For fine-tunes trained without timestamps and prompts: they lose and invent words otherwise. No vocabulary either.
    pub no_timestamps: bool,
}

pub const TINYASR: &str = "tinyasr";
/// The model and the voice detector
pub const TINYASR_FILES: [&str; 2] =
    [concat!(env!("MAGTYPE_TINYASR_DIR"), "/en-ru-uk.tzf"), concat!(env!("MAGTYPE_TINYASR_DIR"), "/silero_vad.onnx")];

pub static MODELS: [Model; 5] = [
    Model {
        id: TINYASR,
        name: "TinyASR",
        about: "Українська, російська, англійська. Лише процесор, текст готовий одразу після зупинки.",
        bytes: 40_461_808,
        file: None,
    },
    Model {
        id: "turbo-uk",
        name: "Whisper Turbo UA",
        about: "Донавчена на українській. Словника не враховує.",
        bytes: 886_381_760,
        file: Some(ModelFile {
            name: "whisper-turbo-uk-Q8_0.gguf",
            sha256: "1fd64a75a196c84a3463e2a96e500aca9346a75dc34c7621a9c89a956593442d",
            hub: None,
            no_timestamps: true,
        }),
    },
    Model {
        id: "turbo",
        name: "Whisper large-v3-turbo",
        about: "Багато мов. Найшвидша з Whisper на відеокарті.",
        bytes: 886_381_728,
        file: Some(ModelFile {
            name: "whisper-large-v3-turbo-Q8_0.gguf",
            sha256: "257aa7ec9121c22c167d5e2c49e3e76b4ba0e6e27ebc13074eba0a80f8190220",
            hub: Some(("handy-computer/whisper-large-v3-turbo-gguf", "18ada752005f5fddef499256f9a458d0b37a203a")),
            no_timestamps: false,
        }),
    },
    Model {
        id: "large",
        name: "Whisper large-v3",
        about: "Багато мов. Повільніша за turbo, точніша.",
        bytes: 1_668_741_440,
        file: Some(ModelFile {
            name: "whisper-large-v3-Q8_0.gguf",
            sha256: "2fa1a5f179f8a511a53e2108db270aa4af3ce08cd976af4180e2854666bb4ba3",
            hub: Some(("handy-computer/whisper-large-v3-gguf", "274ad1d1cf680b7ee53cc70f78461394cd3a344b")),
            no_timestamps: false,
        }),
    },
    Model {
        id: "parakeet",
        name: "Parakeet Ultra",
        about: "Швидка на процесорі, слабша на англійських словах усередині українських речень.",
        bytes: 740_363_168,
        file: Some(ModelFile {
            name: "parakeet-ultra-Q8_0.gguf",
            sha256: "007a59761e9258779f189df396b50d12b83bb5b79e66df4b955c230d2f2a0a59",
            hub: Some(("handy-computer/parakeet-ultra-gguf", "a1539be1b849ea7463b88343e5277b373d0c4ea9")),
            no_timestamps: false,
        }),
    },
];

pub fn find(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.id == id)
}

/// The model a file on the disk is, by its name.
pub fn by_path(path: &Path) -> Option<&'static ModelFile> {
    MODELS.iter().filter_map(|model| model.file.as_ref()).find(|file| path.file_name() == Some(file.name.as_ref()))
}

impl Model {
    pub fn no_timestamps(&self) -> bool {
        self.file.as_ref().is_some_and(|file| file.no_timestamps)
    }

    /// Whether the model can be used right now. A finished download only gets its name after the hash matched.
    pub fn ready(&self) -> bool {
        match self.file {
            None => TINYASR_FILES.iter().all(|file| Path::new(file).is_file()),
            Some(_) => self.path().is_some(),
        }
    }

    /// The whole file on the disk.
    pub fn path(&self) -> Option<PathBuf> {
        let name = self.file.as_ref()?.name;
        folders().into_iter().map(|folder| folder.join(name)).find(|path| size(path) == Some(self.bytes))
    }

    /// A download that was stopped, and how much of it there is.
    pub fn part(&self) -> Option<(PathBuf, u64)> {
        let name = part_name(self.file.as_ref()?);
        folders().into_iter().map(|folder| folder.join(&name)).find_map(|path| size(&path).map(|bytes| (path, bytes)))
    }

    /// Deletes the file and any part of it.
    pub fn delete(&self) -> Result<(), String> {
        for path in [self.path(), self.part().map(|(path, _)| path)].into_iter().flatten() {
            fs::remove_file(&path).map_err(|e| format!("не вдалося видалити {}: {e}", path.display()))?;
        }
        Ok(())
    }

    /// Downloads the file, going on from the part that is already there.
    pub fn download(&self, progress: &Progress) -> Result<(), String> {
        let (file, (repo, commit)) =
            self.file.as_ref().and_then(|file| Some((file, file.hub?))).ok_or("немає посилання")?;
        let url = format!("https://huggingface.co/{repo}/resolve/{commit}/{}", file.name);
        let part = self.part().map_or_else(|| download_folder().join(part_name(file)), |(path, _)| path);
        let agent = ureq::Agent::config_builder()
            .https_only(true)
            .timeout_connect(Some(Duration::from_secs(60)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .build()
            .into();
        fetch(&agent, &url, &part, self.bytes, file.sha256, progress)
    }
}

/// What a running download tells, and how to stop it.
#[derive(Default)]
pub struct Progress {
    pub received: AtomicU64,
    pub cancelled: AtomicBool,
}

const CANCELLED: &str = "зупинено";

/// Downloads into `part` and drops the ".part" from its name once the hash is right. A wrong file is deleted, so that
/// the next try starts clean; a stopped or broken download keeps what it has.
fn fetch(
    agent: &ureq::Agent,
    url: &str,
    part: &Path,
    bytes: u64,
    sha256: &str,
    progress: &Progress,
) -> Result<(), String> {
    let disk = |e: io::Error| format!("не вдалося записати {}: {e}", part.display());
    fs::create_dir_all(part.parent().unwrap_or(Path::new("/"))).map_err(disk)?;
    let mut have = size(part).filter(|have| *have <= bytes).unwrap_or(0); // more: not a part of this file
    progress.received.store(have, Ordering::Relaxed);
    if have < bytes {
        let mut request = agent.get(url);
        if have > 0 {
            request = request.header("Range", format!("bytes={have}-"));
        }
        let response = request.call().map_err(|e| format!("не вдалося завантажити: {e}"))?;
        if response.status() != 206 {
            have = 0; // the server sent the whole file after all
        }
        // One byte over the size is enough to see that the file is wrong; the hash tells it below
        let mut body = response.into_body().into_reader().take(bytes - have + 1);
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .append(have > 0)
            .truncate(have == 0)
            .open(part)
            .map_err(disk)?;
        let mut buffer = vec![0; 1 << 16];
        loop {
            let count = match body.read(&mut buffer) {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                count => count.map_err(|e| format!("завантаження перервалося: {e}"))?,
            };
            // Checked after the wait for data: by now another try may be writing this file
            if progress.cancelled.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
            if count == 0 {
                break;
            }
            file.write_all(&buffer[..count]).map_err(disk)?;
            have += count as u64;
            progress.received.store(have.min(bytes), Ordering::Relaxed);
        }
        if have < bytes {
            return Err("завантаження перервалося".into());
        }
    }
    if hash(part).map_err(|e| format!("не вдалося прочитати {}: {e}", part.display()))? != sha256 {
        fs::remove_file(part).map_err(disk)?;
        return Err("файл прийшов пошкоджений, завантажте його ще раз".into());
    }
    fs::rename(part, part.with_extension("")).map_err(disk)
}

fn hash(path: &Path) -> io::Result<String> {
    let (mut file, mut hasher, mut buffer) = (File::open(path)?, Context::new(&SHA256), vec![0; 1 << 20]);
    loop {
        match file.read(&mut buffer)? {
            0 => break,
            count => hasher.update(&buffer[..count]),
        }
    }
    Ok(hasher.finish().as_ref().iter().map(|byte| format!("{byte:02x}")).collect())
}

fn part_name(file: &ModelFile) -> String {
    format!("{}.part", file.name)
}

fn size(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().filter(|file| file.is_file()).map(|file| file.len())
}

/// Where models may lie: shared by all users of the machine, or the user's own.
fn folders() -> Vec<PathBuf> {
    let own = config::home().ok().map(|home| home.join(".cache/magtype/models"));
    [Some(PathBuf::from("/var/lib/magtype/models")), own].into_iter().flatten().collect()
}

/// Where new models go: the first folder this user can write to.
pub fn download_folder() -> &'static Path {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| {
        let folders = folders();
        folders.iter().find(|folder| writable(folder)).or(folders.last()).cloned().unwrap_or_default()
    })
}

fn writable(folder: &Path) -> bool {
    let probe = folder.join(format!(".magtype-{}", std::process::id()));
    fs::create_dir_all(folder).and_then(|()| File::create(&probe)).and_then(|_| fs::remove_file(&probe)).is_ok()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    const BODY: &[u8] = b"a model of nineteen";
    const SHA256: &str = "3ad6b4adf2b25c8e44133924cf7cc9f6bd407c1791f3d5c27502e71e7217aeb6";

    /// Answers one request with `body`, as a server that does (206) or does not (200) know ranges. Returns the request.
    fn serve(status: &'static str, body: &'static [u8]) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let server = thread::spawn(move || {
            let mut stream = listener.accept().unwrap().0;
            let head: Vec<String> = BufReader::new(&stream)
                .lines()
                .map(Result::unwrap)
                .take_while(|line| !line.is_empty())
                .map(|line| line.to_lowercase())
                .collect();
            write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
            stream.write_all(body).unwrap();
            head.join("\n")
        });
        (url, server)
    }

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("magtype-{name}-{}", std::process::id()));
            fs::create_dir_all(&folder).unwrap();
            Self(folder)
        }
        fn part(&self) -> PathBuf {
            self.0.join("model.gguf.part")
        }
        fn fetch(&self, url: &str, progress: &Progress) -> Result<(), String> {
            fetch(&ureq::Agent::new_with_defaults(), url, &self.part(), BODY.len() as u64, SHA256, progress)
        }
        fn finished(&self) -> bool {
            !self.part().exists() && fs::read(self.0.join("model.gguf")).is_ok_and(|file| file == BODY)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn a_download_continues_where_it_stopped() {
        let folder = Folder::new("range");
        fs::write(folder.part(), &BODY[..7]).unwrap();
        let (url, server) = serve("206 Partial Content", &BODY[7..]);
        let progress = Progress::default();
        folder.fetch(&url, &progress).unwrap();
        assert!(server.join().unwrap().contains("range: bytes=7-"));
        assert!(folder.finished());
        assert_eq!(progress.received.into_inner(), BODY.len() as u64);
    }

    #[test]
    fn a_server_without_ranges_starts_over() {
        let folder = Folder::new("whole");
        fs::write(folder.part(), "garbage").unwrap();
        let (url, server) = serve("200 OK", BODY);
        folder.fetch(&url, &Progress::default()).unwrap();
        server.join().unwrap();
        assert!(folder.finished());
    }

    #[test]
    fn a_wrong_file_is_deleted() {
        for body in [&b"a model of NINETEEN"[..], b"a model of nineteen and more"] {
            let folder = Folder::new("wrong");
            let (url, server) = serve("200 OK", body);
            assert!(folder.fetch(&url, &Progress::default()).is_err());
            server.join().unwrap();
            assert!(!folder.part().exists() && !folder.finished());
        }
    }

    #[test]
    fn a_broken_or_stopped_download_keeps_its_part() {
        let folder = Folder::new("broken");
        let (url, server) = serve("200 OK", &BODY[..7]);
        assert!(folder.fetch(&url, &Progress::default()).is_err());
        server.join().unwrap();
        assert_eq!(fs::read(folder.part()).unwrap(), &BODY[..7]);

        let (url, server) = serve("206 Partial Content", &BODY[7..]);
        let progress = Progress { cancelled: true.into(), ..Default::default() };
        assert_eq!(folder.fetch(&url, &progress).unwrap_err(), CANCELLED);
        server.join().unwrap();
        assert_eq!(fs::read(folder.part()).unwrap(), &BODY[..7]);
    }

    #[test]
    fn the_catalog_is_sound() {
        for model in &MODELS {
            assert!(std::ptr::eq(find(model.id).unwrap(), model));
            if let Some(file) = &model.file {
                assert_eq!(file.sha256.len(), 64);
                assert!(std::ptr::eq(by_path(Path::new("/any").join(file.name).as_path()).unwrap(), file));
            }
        }
        assert!(find("turbo-uk").unwrap().no_timestamps());
        assert!(by_path(Path::new("/any/other.gguf")).is_none());
    }
}
