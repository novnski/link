//! Versioned, authenticated inventory and bounded file records. Each encrypted
//! block is bound to its archive, file and offset. No generic archive extraction.
use super::*;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Read};

const HEADER: &[u8; 8] = b"MLINKBK\x01";
const AAD: &str = "mlink-backup-inventory-v1";
const BLOCK: usize = 1024 * 1024;
const MAX_INVENTORY: usize = 4 * BLOCK;
const MAX_SIZE: u64 = 64 * 1024 * 1024 * 1024;

#[derive(clap::Args, Debug)]
pub struct Input {
    pub archive: PathBuf,
    #[arg(long)]
    pub key_file: PathBuf,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    bytes: u64,
    sha256: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    version: u32,
    pub id: String,
    created: String,
    pub handoff: bool,
    pub vault_key_id: String,
    key_storage: String,
    files: Vec<Entry>,
}
fn valid_app(s: &str) -> bool {
    let Some(name) = s.strip_suffix(".db") else {
        return false;
    };
    let mut segments = name.split('.');
    let original = segments.next().unwrap_or_default();
    let Some(id) = original.strip_prefix("app_") else {
        return false;
    };
    if id.len() != 20 || !id.bytes().all(|v| v.is_ascii_hexdigit()) {
        return false;
    }
    if let Some(scope) = segments.next()
        && (scope.len() != 64 || !scope.bytes().all(|v| v.is_ascii_hexdigit()))
    {
        return false;
    }
    segments.next().is_none()
}
pub(super) fn app(s: &str) -> bool {
    valid_app(s)
}
impl Manifest {
    pub fn build(
        dir: &Path,
        files: Vec<String>,
        vault: &Vault,
        storage: &str,
        handoff: bool,
    ) -> Result<Self> {
        let mut entries = vec![];
        for path in files {
            let mut f = File::open(dir.join(&path)).map_err(err)?;
            let mut hash = Sha256::new();
            let bytes = std::io::copy(&mut f, &mut hash).map_err(err)?;
            entries.push(Entry {
                path,
                bytes,
                sha256: hex::encode(hash.finalize()),
            });
        }
        let m = Self {
            version: 1,
            id: hex::encode(rand::random::<[u8; 16]>()),
            created: chrono::Utc::now().to_rfc3339(),
            handoff,
            vault_key_id: key_id(vault),
            key_storage: storage.into(),
            files: entries,
        };
        m.validate()?;
        Ok(m)
    }
    fn validate(&self) -> Result<()> {
        if self.version != 1
            || self.id.len() != 32
            || !self.id.bytes().all(|v| v.is_ascii_hexdigit())
            || self.files.len() > 8192
        {
            return Err("Unsupported backup inventory".into());
        }
        let mut paths = BTreeSet::new();
        let mut remaining = MAX_SIZE;
        for e in &self.files {
            if !matches!(e.path.as_str(), "link.db" | "profile.json")
                && !e.path.strip_prefix("app_dbs/").is_some_and(valid_app)
            {
                return Err("Unexpected archive path".into());
            }
            if !paths.insert(e.path.to_lowercase()) || e.bytes > remaining || e.sha256.len() != 64 {
                return Err("Invalid backup length, checksum or duplicate path".into());
            }
            remaining -= e.bytes;
        }
        if !paths.contains("link.db") {
            return Err("Missing main database".into());
        }
        Ok(())
    }
    pub fn public(&self) -> Value {
        let databases = self
            .files
            .iter()
            .filter(|f| f.path.starts_with("app_dbs/"))
            .count();
        let size: u64 = self.files.iter().map(|f| f.bytes).sum();
        json!({"version":self.version,"id":self.id,"created":self.created,"handoff":self.handoff,"appDatabases":databases,"files":self.files.len(),"bytes":size,"sourceKeyStorage":self.key_storage})
    }
    fn block(&self, file: usize, offset: u64) -> String {
        format!("mlink-backup-block-v1/{}/{file}/{offset}", self.id)
    }
    pub fn write(&self, dir: &Path, dest: &Path, key: &Vault) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(parent(dest)).map_err(err)?;
        let meta = key
            .encrypt(AAD, &serde_json::to_vec(self).map_err(err)?)
            .map_err(err)?;
        if meta.len() > MAX_INVENTORY {
            return Err("Backup inventory too large".into());
        }
        tmp.write_all(HEADER)
            .and_then(|_| tmp.write_all(&(meta.len() as u32).to_be_bytes()))
            .and_then(|_| tmp.write_all(&meta))
            .map_err(err)?;
        let mut buffer = vec![0; BLOCK];
        for (index, file) in self.files.iter().enumerate() {
            let mut input = File::open(dir.join(&file.path)).map_err(err)?;
            let mut offset = 0;
            while offset < file.bytes {
                let amount = (file.bytes - offset).min(BLOCK as u64) as usize;
                input.read_exact(&mut buffer[..amount]).map_err(err)?;
                let sealed = key
                    .encrypt(&self.block(index, offset), &buffer[..amount])
                    .map_err(err)?;
                tmp.write_all(&sealed).map_err(err)?;
                offset += amount as u64;
            }
        }
        tmp.as_file().sync_all().map_err(err)?;
        tmp.persist_noclobber(dest).map_err(|e| err(e.error))?;
        sync_dir(parent(dest))
    }
    pub fn extract(&self, mut input: File, dir: &Path, key: &Vault) -> Result<()> {
        fs::create_dir(dir.join("app_dbs")).map_err(err)?;
        let mut buffer = vec![0; BLOCK + 28];
        for (index, file) in self.files.iter().enumerate() {
            let mut builder = fs::OpenOptions::new();
            builder.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                builder.mode(0o600);
            }
            let mut dest = builder.open(dir.join(&file.path)).map_err(err)?;
            let mut hash = Sha256::new();
            let mut offset = 0;
            while offset < file.bytes {
                let amount = (file.bytes - offset).min(BLOCK as u64) as usize;
                let bytes = &mut buffer[..amount + 28];
                input.read_exact(bytes).map_err(|_| "Incomplete archive")?;
                let plain = key
                    .decrypt(&self.block(index, offset), bytes)
                    .map_err(|_| "Invalid archive block")?;
                if plain.len() != amount {
                    return Err("Invalid archive length".into());
                }
                dest.write_all(&plain).map_err(err)?;
                hash.update(&plain);
                offset += amount as u64;
            }
            if hex::encode(hash.finalize()) != file.sha256 {
                return Err("Archive checksum mismatch".into());
            }
            dest.sync_all().map_err(err)?;
        }
        if input.read(&mut [0]).map_err(err)? != 0 {
            return Err("Unexpected data after backup".into());
        }
        sync_dir(&dir.join("app_dbs"))?;
        sync_dir(dir)
    }
}

pub(super) fn open(input: &Input) -> Result<(File, Manifest, Vault)> {
    let vault = key(&input.key_file)?;
    if !input.archive.symlink_metadata().map_err(err)?.is_file() {
        return Err("Expected a regular archive".into());
    }
    let mut f = File::open(&input.archive).map_err(err)?;
    let mut header = [0; 8];
    let mut size = [0; 4];
    f.read_exact(&mut header)
        .and_then(|_| f.read_exact(&mut size))
        .map_err(|_| "Invalid backup header")?;
    let n = u32::from_be_bytes(size) as usize;
    if &header != HEADER || !(28..=MAX_INVENTORY).contains(&n) {
        return Err("Unsupported archive version or inventory".into());
    }
    let mut data = vec![0; n];
    f.read_exact(&mut data)
        .map_err(|_| "Incomplete inventory")?;
    let plain = vault
        .decrypt(AAD, &data)
        .map_err(|_| "Incorrect archive key or damaged inventory")?;
    let info: Manifest =
        serde_json::from_slice(&plain).map_err(|_| "Malformed backup inventory")?;
    info.validate()?;
    Ok((f, info, vault))
}
