//! Reads the names and types of Steam apps from the Steam app cache (binary KeyValues).
//!
//! Two layouts exist, and Steam can switch from one to the other when it updates itself:
//! - `appcache/appinfo.vdf` (versions 39 to 41): a header (`magic`, `universe`, and from v41 the
//!   offset of a string table), then one record per app (`appid`, `size`, 40 or 60 bytes of metadata,
//!   the binary KeyValues of the app) until an `appid` of 0.
//! - `appcache/appinfo/appinfo_00.vdf` .. `appinfo_ff.vdf` (version 42): 256 shards, each with a header
//!   (`magic`, `universe`, `shard`, shard count, app count, index size, string count, string bytes),
//!   an index of 80 bytes per app, the string table, and then one record per app: a 20-byte hash
//!   followed by the binary KeyValues.
//! In both, from v41 the keys of the KeyValues are indexes into the string table.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct App {
    pub id: u32,
    pub name: String,
    /// `game`, `tool`, `dlc`, `demo`, `music`...
    pub kind: String,
}

enum Val {
    Str(String),
    Int(u32),
    Obj(Vec<(String, Val)>),
    Other,
}

fn get<'a>(items: &'a [(String, Val)], key: &str) -> Option<&'a Val> {
    items.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v)
}

fn obj<'a>(items: &'a [(String, Val)], key: &str) -> Option<&'a [(String, Val)]> {
    match get(items, key)? {
        Val::Obj(o) => Some(o),
        _ => None,
    }
}

fn string<'a>(items: &'a [(String, Val)], key: &str) -> Option<&'a str> {
    match get(items, key)? {
        Val::Str(s) => Some(s),
        _ => None,
    }
}

fn int(items: &[(String, Val)], key: &str) -> Option<u32> {
    match get(items, key)? {
        Val::Int(i) => Some(*i),
        _ => None,
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn u8(&mut self) -> Option<u8> {
        let b = *self.buf.get(self.pos)?;
        self.pos += 1;
        Some(b)
    }

    fn skip(&mut self, n: usize) -> Option<()> {
        self.pos = self.pos.checked_add(n).filter(|p| *p <= self.buf.len())?;
        Some(())
    }

    fn u32(&mut self) -> Option<u32> {
        let b = self.buf.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn cstr(&mut self) -> Option<String> {
        let rest = self.buf.get(self.pos..)?;
        let end = rest.iter().position(|b| *b == 0)?;
        let s = String::from_utf8_lossy(&rest[..end]).into_owned();
        self.pos += end + 1;
        Some(s)
    }
}

/// Reads one object, up to its end marker.
fn kv(r: &mut Reader, strings: Option<&[String]>) -> Option<Vec<(String, Val)>> {
    let mut items = Vec::new();
    loop {
        let t = r.u8()?;
        if t == 8 {
            return Some(items);
        }
        let key = match strings {
            Some(table) => table.get(r.u32()? as usize)?.clone(),
            None => r.cstr()?,
        };
        let val = match t {
            0 => Val::Obj(kv(r, strings)?),
            1 => Val::Str(r.cstr()?),
            2 => Val::Int(r.u32()?),
            3 | 4 | 6 => {
                r.skip(4)?;
                Val::Other
            }
            7 | 10 => {
                r.skip(8)?;
                Val::Other
            }
            _ => return None,
        };
        items.push((key, val));
    }
}

/// The apps of the Steam app cache (`appcache` folder) whose id is in `want`. Anything unreadable is skipped.
pub fn read(appcache: &Path, want: &HashSet<u32>) -> Vec<App> {
    if let Ok(buf) = fs::read(appcache.join("appinfo.vdf")) {
        return parse(&buf, want).unwrap_or_default();
    }
    let Ok(rd) = fs::read_dir(appcache.join("appinfo")) else { return Vec::new() };
    let mut out = Vec::new();
    for f in rd.flatten() {
        if let Ok(buf) = fs::read(f.path()) {
            out.extend(parse_shard(&buf, want).unwrap_or_default());
        }
    }
    out
}

/// The app described by the root of a record's KeyValues, if its id is wanted and it has a name and a type.
fn app_of(root: &[(String, Val)], id: Option<u32>, want: &HashSet<u32>) -> Option<App> {
    let info = obj(root, "appinfo")?;
    let id = id.or_else(|| int(info, "appid"))?;
    if !want.contains(&id) {
        return None;
    }
    let common = obj(info, "common")?;
    Some(App { id, name: string(common, "name")?.to_string(), kind: string(common, "type")?.to_lowercase() })
}

/// One shard of the version-42 layout.
fn parse_shard(buf: &[u8], want: &HashSet<u32>) -> Option<Vec<App>> {
    let mut r = Reader { buf, pos: 0 };
    if r.u32()? != 0x0756_442A {
        return None;
    }
    r.skip(12)?; // universe, shard, shard count
    let apps = r.u32()? as usize;
    let index = r.u32()? as usize;
    let strings = r.u32()? as usize;
    // The string table follows the index (and a few bytes of padding); it starts with "appinfo".
    let from = 32usize.checked_add(index)?;
    let at = from + buf.get(from..)?.windows(8).take(64).position(|w| w == b"appinfo\0")?;
    let mut t = Reader { buf, pos: at };
    let mut table = Vec::with_capacity(strings);
    for _ in 0..strings {
        table.push(t.cstr()?);
    }
    let mut out = Vec::new();
    for _ in 0..apps {
        t.skip(20)?; // hash
        let root = kv(&mut t, Some(&table))?;
        out.extend(app_of(&root, None, want));
    }
    Some(out)
}

fn parse(buf: &[u8], want: &HashSet<u32>) -> Option<Vec<App>> {
    let mut r = Reader { buf, pos: 0 };
    let magic = r.u32()?;
    if magic >> 8 != 0x0756_44 {
        return None;
    }
    let version = magic & 0xFF;
    if !(39..=41).contains(&version) {
        return None;
    }
    r.skip(4)?; // universe
    let strings = if version >= 41 {
        let lo = r.u32()? as usize;
        let hi = r.u32()? as usize;
        let mut t = Reader { buf, pos: lo | hi << 32 };
        let count = t.u32()? as usize;
        let mut table = Vec::with_capacity(count);
        for _ in 0..count {
            table.push(t.cstr()?);
        }
        Some(table)
    } else {
        None
    };
    // appid, size, then infoState (4), lastUpdated (4), token (8), sha1 (20), changeNumber (4) and,
    // from v40, the 20-byte hash of the binary data.
    let meta = if version >= 40 { 60 } else { 40 };

    let mut out = Vec::new();
    loop {
        let id = r.u32()?;
        if id == 0 {
            break;
        }
        let size = r.u32()? as usize;
        let start = r.pos;
        if want.contains(&id) && size >= meta {
            let mut rec = Reader { buf, pos: start + meta };
            if let Some(root) = kv(&mut rec, strings.as_deref()) {
                out.extend(app_of(&root, Some(id), want));
            }
        }
        r.pos = start;
        r.skip(size)?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_v41_record() {
        // String table: 0 = appinfo, 1 = common, 2 = name, 3 = type.
        let mut rec = vec![0u8; 60];
        rec.extend([0, 0, 0, 0, 0]); // object, key 0
        rec.extend([0, 1, 0, 0, 0]); // object, key 1
        rec.extend([1, 2, 0, 0, 0]);
        rec.extend(b"Portal\0");
        rec.extend([1, 3, 0, 0, 0]);
        rec.extend(b"Game\0");
        rec.extend([8, 8, 8]);

        let mut file = Vec::new();
        file.extend(0x0756_4429u32.to_le_bytes());
        file.extend(1u32.to_le_bytes());
        let table_at = 16 + 8 + rec.len() + 4;
        file.extend((table_at as u64).to_le_bytes());
        file.extend(400u32.to_le_bytes());
        file.extend((rec.len() as u32).to_le_bytes());
        file.extend(&rec);
        file.extend(0u32.to_le_bytes());
        file.extend(4u32.to_le_bytes());
        for s in ["appinfo", "common", "name", "type"] {
            file.extend(s.as_bytes());
            file.push(0);
        }

        let apps = parse(&file, &HashSet::from([400])).unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!((apps[0].id, apps[0].name.as_str(), apps[0].kind.as_str()), (400, "Portal", "game"));
        assert!(parse(&file, &HashSet::from([5])).unwrap().is_empty());
    }

    #[test]
    fn reads_a_v42_shard() {
        // String table: 0 = appinfo, 1 = appid, 2 = common, 3 = name, 4 = type.
        let strings = ["appinfo", "appid", "common", "name", "type"];
        let mut rec = vec![7u8; 20]; // hash
        rec.extend([0, 0, 0, 0, 0]); // object "appinfo"
        rec.extend([2, 1, 0, 0, 0, 0x90, 0x01, 0, 0]); // appid = 400
        rec.extend([0, 2, 0, 0, 0]); // object "common"
        rec.extend([1, 3, 0, 0, 0]);
        rec.extend(b"Portal\0");
        rec.extend([1, 4, 0, 0, 0]);
        rec.extend(b"Game\0");
        rec.extend([8, 8, 8]);

        let mut file = Vec::new();
        file.extend(0x0756_442Au32.to_le_bytes());
        for v in [1u32, 0x90, 256, 1, 80, strings.len() as u32, 0] {
            file.extend(v.to_le_bytes());
        }
        file.extend(vec![0u8; 80]); // index
        file.extend([0u8; 12]); // padding before the string table
        for s in strings {
            file.extend(s.as_bytes());
            file.push(0);
        }
        file.extend(&rec);

        let apps = parse_shard(&file, &HashSet::from([400])).unwrap();
        assert_eq!(apps.len(), 1);
        assert_eq!((apps[0].id, apps[0].name.as_str(), apps[0].kind.as_str()), (400, "Portal", "game"));
        assert!(parse_shard(&file, &HashSet::from([5])).unwrap().is_empty());
    }

    /// Manual check on a PC with Steam: `cargo test live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_appinfo() {
        let path = std::path::PathBuf::from(r"C:\Program Files (x86)\Steam\appcache");
        let want: HashSet<u32> = (0..3_000_000).collect();
        let apps = read(&path, &want);
        println!("{} apps", apps.len());
        for a in apps.iter().filter(|a| a.kind == "game").take(15) {
            println!("{} {} [{}]", a.id, a.name, a.kind);
        }
    }
}
