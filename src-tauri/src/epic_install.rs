//! Installing an Epic game without the Epic Games Launcher, the way the open-source launchers
//! (Legendary, Heroic) do it: Epic publishes no installer, only a manifest that lists the files of
//! the game and the compressed chunks they are made of. Lumen downloads the chunks, puts the files
//! together and checks each against its SHA-1.
//!
//! A game is built in `<game folder>\.lumen-downloads\epic-<app>` and moved to its own folder when
//! complete, so an interrupted download goes on where it stopped. What was installed is kept in
//! `epic-installed.json`: it is how the library finds the game and how Lumen uninstalls it.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha1::{Digest, Sha1};

use crate::accounts::{self, send, Body};
use crate::jobs::{self, Handle};
use crate::model::Game;
use crate::{space, store};

const ASSET_URL: &str = "https://launcher-public-service-prod06.ol.epicgames.com/launcher/api/public/assets/v2/platform/Windows";
const CATALOG_URL: &str = "https://catalog-public-service-prod06.ol.epicgames.com/catalog/api/shared/namespace";
const DOWNLOADS: &str = ".lumen-downloads";
const RECORD: &str = "epic-installed.json";
/// Chunks asked for at the same time.
const PARALLEL: usize = 8;
/// Parts of a file prepared together.
const BATCH: usize = 16;
/// Chunks shared by several files are kept in memory, up to this many.
const KEPT_CHUNKS: usize = 384;

// ---------------------------------------------------------------------------
// The manifest
// ---------------------------------------------------------------------------

type Guid = [u32; 4];

#[derive(Debug, Default)]
struct Chunk {
    hash: u64,
    sha: [u8; 20],
    group: u8,
}

#[derive(Debug)]
struct Part {
    guid: Guid,
    offset: u32,
    size: u32,
}

#[derive(Debug)]
struct Entry {
    name: String,
    sha: [u8; 20],
    parts: Vec<Part>,
    /// The optional parts of the game this file belongs to (none: always needed).
    tags: Vec<String>,
}

impl Entry {
    fn size(&self) -> u64 {
        self.parts.iter().map(|p| p.size as u64).sum()
    }
}

#[derive(Debug)]
struct Manifest {
    feature: u32,
    exe: String,
    command: String,
    chunks: HashMap<Guid, Chunk>,
    files: Vec<Entry>,
}

impl Manifest {
    fn size(&self) -> u64 {
        self.files.iter().map(Entry::size).sum()
    }
}

/// Reads the little-endian fields of manifests and chunks, never past the end.
struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Option<&'a [u8]> {
        let out = self.buf.get(self.pos..self.pos.checked_add(n)?)?;
        self.pos += n;
        Some(out)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }
    fn u8(&mut self) -> Option<u8> {
        Some(self.array::<1>()?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.array()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.array()?))
    }
    fn guid(&mut self) -> Option<Guid> {
        Some([self.u32()?, self.u32()?, self.u32()?, self.u32()?])
    }
    /// A length (negative for UTF-16), then the text with its final zero.
    fn text(&mut self) -> Option<String> {
        let n = self.u32()? as i32;
        if n >= 0 {
            let b = self.bytes(n as usize)?;
            Some(String::from_utf8_lossy(b.strip_suffix(&[0]).unwrap_or(b)).into_owned())
        } else {
            let b = self.bytes((n.unsigned_abs() as usize).checked_mul(2)?)?;
            let wide: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
            Some(String::from_utf16_lossy(&wide))
        }
    }
    /// A count of records that each take at least one byte, so a damaged one can't ask for more than there is.
    fn count(&mut self) -> Option<usize> {
        let n = self.u32()? as usize;
        (n <= self.buf.len()).then_some(n)
    }
}

fn inflate(data: &[u8], limit: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data).take(limit).read_to_end(&mut out).ok()?;
    Some(out)
}

/// The binary manifest (the JSON one of very old games is not read).
fn parse_manifest(data: &[u8]) -> Option<Manifest> {
    let mut r = Reader { buf: data, pos: 0 };
    if r.u32()? != 0x44BE_C00C {
        return None;
    }
    let header = r.u32()? as usize;
    let _plain_size = r.u32()?;
    let _packed_size = r.u32()?;
    r.bytes(20)?;
    let compressed = r.u8()? & 1 != 0;
    let rest = data.get(header..)?;
    let body = if compressed { inflate(rest, 1 << 30)? } else { rest.to_vec() };

    // Every section starts with its size, which also covers fields newer than this reader.
    let mut r = Reader { buf: &body, pos: 0 };
    let meta_size = r.u32()? as usize;
    let _data_version = r.u8()?;
    let feature = r.u32()?;
    let _is_file_data = r.u8()?;
    let _app_id = r.u32()?;
    let _app_name = r.text()?;
    let _build_version = r.text()?;
    let exe = r.text()?;
    let command = r.text()?;

    let start = meta_size;
    r.pos = start;
    let size = r.u32()? as usize;
    let _version = r.u8()?;
    let n = r.count()?;
    let guids = (0..n).map(|_| r.guid()).collect::<Option<Vec<_>>>()?;
    let hashes = (0..n).map(|_| r.u64()).collect::<Option<Vec<_>>>()?;
    let shas = (0..n).map(|_| r.array::<20>()).collect::<Option<Vec<_>>>()?;
    let groups = r.bytes(n)?;
    let chunks = (0..n).map(|i| (guids[i], Chunk { hash: hashes[i], sha: shas[i], group: groups[i] })).collect();

    let start = start.checked_add(size)?;
    r.pos = start;
    let _size = r.u32()?;
    let _version = r.u8()?;
    let n = r.count()?;
    let names = (0..n).map(|_| r.text()).collect::<Option<Vec<_>>>()?;
    for _ in 0..n {
        r.text()?; // symbolic link target
    }
    let shas = (0..n).map(|_| r.array::<20>()).collect::<Option<Vec<_>>>()?;
    r.bytes(n)?; // flags
    let tags = (0..n).map(|_| (0..r.count()?).map(|_| r.text()).collect::<Option<Vec<_>>>()).collect::<Option<Vec<_>>>()?;
    let mut files = Vec::with_capacity(n);
    for ((name, sha), tags) in names.into_iter().zip(shas).zip(tags) {
        let mut parts = Vec::new();
        for _ in 0..r.count()? {
            let begin = r.pos;
            let length = r.u32()? as usize;
            parts.push(Part { guid: r.guid()?, offset: r.u32()?, size: r.u32()? });
            r.pos = begin.checked_add(length)?;
        }
        files.push(Entry { name, sha, parts, tags });
    }
    Some(Manifest { feature, exe, command, chunks, files })
}

/// Where a chunk is, under the folder of the manifest.
fn chunk_path(feature: u32, guid: &Guid, chunk: &Chunk) -> String {
    let dir = match feature {
        15.. => "ChunksV4",
        6.. => "ChunksV3",
        3.. => "ChunksV2",
        _ => "Chunks",
    };
    let id: String = guid.iter().map(|g| format!("{g:08X}")).collect();
    format!("{dir}/{:02}/{:016X}_{id}.chunk", chunk.group, chunk.hash)
}

/// The content of a downloaded chunk.
fn parse_chunk(data: &[u8]) -> Option<Vec<u8>> {
    let mut r = Reader { buf: data, pos: 0 };
    if r.u32()? != 0xB1FE_3AA2 {
        return None;
    }
    let _version = r.u32()?;
    let header = r.u32()? as usize;
    let _packed_size = r.u32()?;
    r.guid()?;
    let _hash = r.u64()?;
    let compressed = r.u8()? & 1 != 0;
    let rest = data.get(header..)?;
    if compressed { inflate(rest, 1 << 26) } else { Some(rest.to_vec()) }
}

/// A file name of a manifest as a relative path that can't leave the game folder.
fn safe_path(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in name.split(['/', '\\']) {
        if part.is_empty() || part == "." || part == ".." || part.contains(':') {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

/// Fortnite's extra content: high resolution textures and what the game fetches by itself while
/// playing. The same files the list of Legendary leaves out of a basic installation.
fn optional_tag(app: &str, tag: &str) -> bool {
    app == "Fortnite" && (tag.contains("Optional") || tag == "FortniteBROnDemand")
}

/// Drops the files that only belong to optional parts. Other games are installed whole: what their
/// tags mean is not known.
fn keep_required(manifest: &mut Manifest, app: &str) {
    manifest.files.retain(|f| f.tags.is_empty() || f.tags.iter().any(|t| !optional_tag(app, t)));
}

// ---------------------------------------------------------------------------
// Epic's services
// ---------------------------------------------------------------------------

/// The `namespace`, catalog item and app of a game, from its launcher link.
fn target(uri: &str) -> Option<(&str, &str, &str)> {
    let rest = uri.strip_prefix("com.epicgames.launcher://apps/")?.split('?').next()?;
    let mut parts = rest.split("%3A");
    let (ns, item, app) = (parts.next()?, parts.next()?, parts.next()?);
    let plain = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    (plain(ns) && plain(item) && plain(app)).then_some((ns, item, app))
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(15)).timeout_read(Duration::from_secs(60)).build()
}

fn get_bytes(agent: &ureq::Agent, url: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    agent.get(url).call().ok()?.into_reader().take(1 << 28).read_to_end(&mut out).ok()?;
    Some(out)
}

/// The current manifest of a game and the address its chunks are under.
fn manifest(access: &str, ns: &str, item: &str, app: &str) -> Result<(Manifest, String), String> {
    let auth = format!("bearer {access}");
    let url = format!("{ASSET_URL}/namespace/{ns}/catalogItem/{item}/app/{app}/label/Live");
    let answer = send("GET", &url, &[("Authorization", &auth)], Body::None).map_err(|e| e.message())?;
    let places = answer["elements"][0]["manifests"].as_array().map(Vec::as_slice).unwrap_or_default();
    let agent = agent();
    for place in places {
        let Some(uri) = place["uri"].as_str().filter(|u| u.starts_with("http")) else { continue };
        let mut request = agent.get(uri);
        for p in place["queryParams"].as_array().map(Vec::as_slice).unwrap_or_default() {
            if let (Some(n), Some(v)) = (p["name"].as_str(), p["value"].as_str()) {
                request = request.query(n, v);
            }
        }
        let mut data = Vec::new();
        let read = request.call().ok().and_then(|r| r.into_reader().take(1 << 28).read_to_end(&mut data).ok());
        if let (Some(_), Some(mut m), Some((base, _))) = (read, parse_manifest(&data), uri.rsplit_once('/')) {
            keep_required(&mut m, app);
            return Ok((m, base.to_string()));
        }
    }
    Err(crate::t!("Epic's download information for this game could not be read.", "Informațiile de descărcare Epic pentru acest joc nu au putut fi citite.").into())
}

/// The installed size of a game.
pub fn installed_size(data_dir: &Path, uri: &str) -> Option<u64> {
    let (ns, item, app) = target(uri)?;
    let access = accounts::epic_session(data_dir).ok()?.access;
    Some(manifest(&access, ns, item, app).ok()?.0.size())
}

/// The folder name Epic uses for a game; games that need another launcher are refused.
fn folder_of(access: &str, ns: &str, item: &str, title: &str) -> Result<String, String> {
    let auth = format!("bearer {access}");
    let url = format!("{CATALOG_URL}/{ns}/bulk/items?id={item}&country=US&locale=en-US");
    let answer = send("GET", &url, &[("Authorization", &auth)], Body::None).map_err(|e| e.message())?;
    let attributes = &answer[item]["customAttributes"];
    if let Some(other) = attributes["ThirdPartyManagedApp"]["value"].as_str() {
        return Err(crate::t!(format!("This game is installed by {other}, not by Epic."), format!("Acest joc este instalat de {other}, nu de Epic.")));
    }
    Ok(jobs::folder_name(attributes["FolderName"]["value"].as_str().unwrap_or(title)))
}

// ---------------------------------------------------------------------------
// Installing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Installed {
    name: String,
    dir: String,
    exe: String,
    command: String,
    size: u64,
    /// The files Lumen wrote: uninstalling removes these and nothing else.
    files: Vec<String>,
}

fn records(data_dir: &Path) -> BTreeMap<String, Installed> {
    store::load(data_dir, RECORD)
}

/// Starts downloading a game in the background.
pub fn start(data_dir: &Path, game: &Game, folders: &[String]) -> Result<(), String> {
    let folder = folders.iter().map(PathBuf::from).find(|f| f.is_dir()).ok_or(crate::t!(
        "Add a game folder first (Settings → Game folders): Epic games are installed there.",
        "Adaugă întâi un folder de jocuri (Setări → Foldere cu jocuri): acolo se instalează jocurile Epic."
    ))?;
    let (ns, item, app) = target(&game.launch_uri).ok_or(crate::t!("Invalid game.", "Joc invalid."))?;
    let (ns, item, app, name) = (ns.to_string(), item.to_string(), app.to_string(), game.name.clone());
    let data_dir = data_dir.to_path_buf();
    jobs::start(&game.id, move |job| run(&data_dir, &folder, [&ns, &item, &app], &name, job));
    Ok(())
}

fn run(data_dir: &Path, folder: &Path, [ns, item, app]: [&str; 3], name: &str, job: &Handle) -> Result<(), String> {
    let access = accounts::epic_session(data_dir)?.access;
    let into = folder.join(folder_of(&access, ns, item, name)?);
    if fs::read_dir(&into).is_ok_and(|mut d| d.next().is_some()) {
        return Err(crate::t!(format!("The folder {} already exists and is not empty.", into.display()), format!("Folderul {} există deja și nu este gol.", into.display())));
    }
    let (manifest, base) = manifest(&access, ns, item, app)?;
    let total = manifest.size();
    let staging = folder.join(DOWNLOADS).join(format!("epic-{app}"));
    fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    job.update(|p| p.total = total);
    build(&manifest, &base, &staging, total, job)?;

    let _ = fs::remove_dir(&into);
    fs::rename(&staging, &into).map_err(|e| e.to_string())?;
    let _ = fs::remove_dir(folder.join(DOWNLOADS));
    let mut all = records(data_dir);
    all.insert(
        app.to_string(),
        Installed {
            name: name.to_string(),
            dir: into.to_string_lossy().into_owned(),
            exe: manifest.exe.clone(),
            command: manifest.command.clone(),
            size: total,
            files: manifest.files.iter().map(|f| f.name.clone()).collect(),
        },
    );
    store::save(data_dir, RECORD, &all);
    Ok(())
}

fn has_sha(path: &Path, size: u64, sha: &[u8; 20]) -> bool {
    if fs::metadata(path).map(|m| m.len()).ok() != Some(size) {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else { return false };
    let mut hasher = Sha1::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => hasher.update(&buffer[..n]),
            Err(_) => return false,
        }
    }
    hasher.finalize().as_slice() == sha
}

fn fetch_chunk(agent: &ureq::Agent, url: &str, sha: &[u8; 20]) -> Option<Vec<u8>> {
    (0..3).find_map(|_| parse_chunk(&get_bytes(agent, url)?).filter(|c| Sha1::digest(c).as_slice() == sha))
}

/// Writes every file of the manifest into `staging`; the ones already complete are kept.
fn build(manifest: &Manifest, base: &str, staging: &Path, total: u64, job: &Handle) -> Result<(), String> {
    let damaged = || crate::t!("The download information is damaged.", "Informațiile de descărcare sunt deteriorate.").to_string();
    let failed = || crate::t!("The download stopped. Try again: it goes on from where it was.", "Descărcarea s-a oprit. Încearcă din nou: continuă de unde a rămas.").to_string();
    let disk = |e: std::io::Error| e.to_string();

    let mut done = 0u64;
    let mut missing = Vec::new();
    for entry in &manifest.files {
        if job.cancelled() {
            return Err("cancelled".into());
        }
        let path = staging.join(safe_path(&entry.name).ok_or_else(damaged)?);
        if has_sha(&path, entry.size(), &entry.sha) {
            done += entry.size();
            job.update(|p| p.done = done);
        } else {
            missing.push((entry, path));
        }
    }
    if space::free_bytes(staging).is_some_and(|free| free < total.saturating_sub(done)) {
        return Err(crate::t!("Not enough free space on the drive of the game folder.", "Nu este destul spațiu liber pe discul folderului de jocuri.").into());
    }

    // How many parts still need each chunk.
    let mut uses: HashMap<Guid, usize> = HashMap::new();
    for part in missing.iter().flat_map(|(e, _)| &e.parts) {
        *uses.entry(part.guid).or_default() += 1;
    }
    let agent = agent();
    let mut kept: HashMap<Guid, Vec<u8>> = HashMap::new();
    for (entry, path) in missing {
        fs::create_dir_all(path.parent().ok_or_else(damaged)?).map_err(disk)?;
        let mut file = fs::File::create(&path).map_err(disk)?;
        let mut hasher = Sha1::new();
        for batch in entry.parts.chunks(BATCH) {
            if job.cancelled() {
                return Err("cancelled".into());
            }
            let mut wanted: Vec<Guid> = batch.iter().map(|p| p.guid).filter(|g| !kept.contains_key(g)).collect();
            wanted.sort_unstable();
            wanted.dedup();
            for group in wanted.chunks(PARALLEL) {
                let fetched: Vec<(Guid, Option<Vec<u8>>)> = std::thread::scope(|s| {
                    let threads: Vec<_> = group
                        .iter()
                        .map(|&guid| {
                            let agent = &agent;
                            s.spawn(move || {
                                let chunk = manifest.chunks.get(&guid);
                                (guid, chunk.and_then(|c| fetch_chunk(agent, &format!("{base}/{}", chunk_path(manifest.feature, &guid, c)), &c.sha)))
                            })
                        })
                        .collect();
                    threads.into_iter().filter_map(|t| t.join().ok()).collect()
                });
                for (guid, data) in fetched {
                    kept.insert(guid, data.ok_or_else(failed)?);
                }
            }
            for part in batch {
                let data = kept.get(&part.guid).ok_or_else(failed)?;
                let slice = data.get(part.offset as usize..(part.offset as usize).saturating_add(part.size as usize)).ok_or_else(damaged)?;
                file.write_all(slice).map_err(disk)?;
                hasher.update(slice);
                done += part.size as u64;
                if let Some(n) = uses.get_mut(&part.guid) {
                    *n = n.saturating_sub(1);
                }
            }
            job.update(|p| p.done = done);
            kept.retain(|g, _| uses.get(g).is_some_and(|&n| n > 0));
            // Too many shared chunks at once: the extra ones are downloaded again later.
            while kept.len() > KEPT_CHUNKS {
                let Some(&any) = kept.keys().next() else { break };
                kept.remove(&any);
            }
        }
        if hasher.finalize().as_slice() != entry.sha {
            return Err(failed());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// The installed games
// ---------------------------------------------------------------------------

/// The games Lumen installed that are still on disk.
pub fn scan(data_dir: &Path) -> Vec<Game> {
    records(data_dir)
        .into_iter()
        .filter_map(|(app, r)| {
            let exe = Path::new(&r.dir).join(safe_path(&r.exe)?);
            exe.is_file().then(|| Game {
                id: format!("epic:{app}"),
                source: "epic".into(),
                installed: true,
                kind: String::new(),
                name: r.name,
                install_dir: r.dir,
                launch_uri: exe.to_string_lossy().into_owned(),
                launch_args: r.command.split_whitespace().map(str::to_owned).collect(),
                cover: Vec::new(),
                hero: Vec::new(),
                logo: Vec::new(),
                size_bytes: r.size,
                icon: None,
            })
        })
        .collect()
}

/// The arguments the Epic launcher passes to a game so it can sign the player in. Without a
/// connection the game starts without them (offline).
pub fn sign_in_args(data_dir: &Path, game: &Game) -> Vec<String> {
    let Some(app) = game.id.strip_prefix("epic:").filter(|a| records(data_dir).contains_key(*a)) else { return Vec::new() };
    let Ok(session) = accounts::epic_session(data_dir) else { return Vec::new() };
    let auth = format!("bearer {}", session.access);
    let url = "https://account-public-service-prod03.ol.epicgames.com/account/api/oauth/exchange";
    let Some(code) = send("GET", url, &[("Authorization", &auth)], Body::None).ok().and_then(|v| v["code"].as_str().map(str::to_owned)) else { return Vec::new() };
    vec![
        "-AUTH_LOGIN=unused".into(),
        format!("-AUTH_PASSWORD={code}"),
        "-AUTH_TYPE=exchangecode".into(),
        format!("-epicapp={app}"),
        "-epicenv=Prod".into(),
        "-EpicPortal".into(),
        format!("-epicusername={}", session.name),
        format!("-epicuserid={}", session.account),
        "-epiclocale=en".into(),
    ]
}

/// Removes a game Lumen installed: only the files it wrote, then the folders left empty (saves and
/// other files the game added stay). `None` when Lumen did not install this game.
pub fn uninstall(data_dir: &Path, game: &Game) -> Option<Result<(), String>> {
    let app = game.id.strip_prefix("epic:")?;
    let mut all = records(data_dir);
    let record = all.get(app).filter(|r| r.dir == game.install_dir)?.clone();
    Some(remove_files(Path::new(&record.dir), &record.files).map(|()| {
        all.remove(app);
        store::save(data_dir, RECORD, &all);
    }))
}

fn remove_files(root: &Path, files: &[String]) -> Result<(), String> {
    let mut folders = Vec::new();
    for path in files.iter().filter_map(|f| safe_path(f)) {
        let full = root.join(&path);
        match fs::remove_file(&full) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(crate::t!(format!("Could not delete {}: {e}", full.display()), format!("Nu am putut șterge {}: {e}", full.display()))),
        }
        folders.extend(path.ancestors().skip(1).filter(|a| !a.as_os_str().is_empty()).map(|a| root.join(a)));
    }
    // The deepest first; a folder that still holds something is left alone.
    folders.sort_by_key(|f| std::cmp::Reverse(f.components().count()));
    folders.dedup();
    for f in folders {
        let _ = fs::remove_dir(f);
    }
    let _ = fs::remove_dir(root);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(out: &mut Vec<u8>, s: &str) {
        out.extend((s.len() as u32 + 1).to_le_bytes());
        out.extend(s.as_bytes());
        out.push(0);
    }

    fn section(body: &[u8]) -> Vec<u8> {
        let mut out = (body.len() as u32 + 4).to_le_bytes().to_vec();
        out.extend(body);
        out
    }

    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    #[test]
    fn a_binary_manifest_is_read() {
        let guid = |out: &mut Vec<u8>| [1u32, 2, 3, 4].iter().for_each(|g| out.extend(g.to_le_bytes()));
        let mut meta = vec![0u8];
        meta.extend(18u32.to_le_bytes());
        meta.push(0);
        meta.extend(7u32.to_le_bytes());
        for s in ["App", "1.0", "bin/game.exe", "-x"] {
            text(&mut meta, s);
        }
        let mut chunks = vec![0u8];
        chunks.extend(1u32.to_le_bytes());
        guid(&mut chunks);
        chunks.extend(0xABu64.to_le_bytes());
        chunks.extend([9u8; 20]);
        chunks.push(5);
        chunks.extend([0u8; 12]);
        let mut files = vec![0u8];
        files.extend(1u32.to_le_bytes());
        text(&mut files, "bin/game.exe");
        text(&mut files, "");
        files.extend([8u8; 20]);
        files.push(0);
        files.extend(0u32.to_le_bytes());
        files.extend(1u32.to_le_bytes());
        files.extend(28u32.to_le_bytes());
        guid(&mut files);
        files.extend(2u32.to_le_bytes());
        files.extend(10u32.to_le_bytes());
        let body: Vec<u8> = [section(&meta), section(&chunks), section(&files)].concat();
        let mut data = Vec::new();
        for n in [0x44BE_C00Cu32, 41, body.len() as u32, 0] {
            data.extend(n.to_le_bytes());
        }
        data.extend([0u8; 20]);
        data.push(1);
        data.extend(18u32.to_le_bytes());
        data.extend(zlib(&body));

        let m = parse_manifest(&data).expect("a manifest");
        assert_eq!((m.exe.as_str(), m.command.as_str(), m.size()), ("bin/game.exe", "-x", 10));
        assert_eq!(m.files[0].parts[0].offset, 2);
        let chunk = &m.chunks[&[1, 2, 3, 4]];
        assert_eq!(chunk_path(m.feature, &[1, 2, 3, 4], chunk), "ChunksV4/05/00000000000000AB_00000001000000020000000300000004.chunk");
        assert!(parse_manifest(&data[..30]).is_none());
    }

    #[test]
    fn optional_content_is_left_out() {
        let entry = |tags: &[&str]| Entry { name: tags.join("+"), sha: [0; 20], parts: Vec::new(), tags: tags.iter().map(|t| t.to_string()).collect() };
        let files = || vec![entry(&[]), entry(&["FortniteBR"]), entry(&["FortniteBROnDemand"]), entry(&["StartupOptional"]), entry(&["StartupOptional", "Startup"]), entry(&["FortniteBREpicOnDemand"])];
        let mut m = Manifest { feature: 0, exe: String::new(), command: String::new(), chunks: HashMap::new(), files: files() };
        keep_required(&mut m, "Fortnite");
        let kept: Vec<&str> = m.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(kept, ["", "FortniteBR", "StartupOptional+Startup", "FortniteBREpicOnDemand"]);
        m.files = files();
        keep_required(&mut m, "Sugar");
        assert_eq!(m.files.len(), 6);
    }

    #[test]
    fn a_compressed_chunk_is_opened() {
        let mut data = Vec::new();
        for n in [0xB1FE_3AA2u32, 3, 41, 0, 1, 2, 3, 4] {
            data.extend(n.to_le_bytes());
        }
        data.extend(0u64.to_le_bytes());
        data.push(1);
        data.extend(zlib(b"hello"));
        assert_eq!(parse_chunk(&data).as_deref(), Some(&b"hello"[..]));
    }

    #[test]
    fn file_names_cannot_leave_the_game_folder() {
        assert_eq!(safe_path("a/b.txt"), Some(PathBuf::from("a").join("b.txt")));
        for bad in ["../x", "a/../../x", "C:/x", "/x", ""] {
            assert_eq!(safe_path(bad), None, "{bad}");
        }
        assert_eq!(target("com.epicgames.launcher://apps/fn%3Aabc%3AFortnite?action=install"), Some(("fn", "abc", "Fortnite")));
        assert_eq!(target("com.epicgames.launcher://apps/Sugar?action=launch"), None);
    }

    #[test]
    fn uninstalling_removes_only_what_was_installed() {
        let root = std::env::temp_dir().join(format!("lumen-epic-test-{}", std::process::id()));
        fs::create_dir_all(root.join("data")).unwrap();
        fs::write(root.join("data").join("a.bin"), "a").unwrap();
        fs::write(root.join("save.txt"), "mine").unwrap();
        remove_files(&root, &["data/a.bin".into()]).unwrap();
        assert!(!root.join("data").exists() && root.join("save.txt").is_file());
        let _ = fs::remove_dir_all(&root);
    }

    /// Reads the real manifest of an owned game, without downloading it:
    /// `cargo test real_manifest -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_manifest() {
        let dir = PathBuf::from(std::env::var("APPDATA").unwrap()).join("dev.lumen.launcher");
        let owned: Value = store::load(&dir, "owned-epic.json");
        let (ns, item, app) = target(owned["games"][0]["installUri"].as_str().unwrap()).unwrap();
        let access = accounts::epic_session(&dir).unwrap().access;
        println!("folder={:?}", folder_of(&access, ns, item, app));
        let (m, base) = manifest(&access, ns, item, app).unwrap();
        println!("app={app} feature={} files={} chunks={} size={} exe={}", m.feature, m.files.len(), m.chunks.len(), m.size(), m.exe);
        let part = &m.files.iter().find(|f| !f.parts.is_empty()).unwrap().parts[0];
        let chunk = &m.chunks[&part.guid];
        let url = format!("{base}/{}", chunk_path(m.feature, &part.guid, chunk));
        println!("first chunk ok={}", fetch_chunk(&agent(), &url, &chunk.sha).is_some());
    }
}
