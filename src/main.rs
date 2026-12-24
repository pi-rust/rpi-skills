use std::collections::{BTreeMap, HashSet};
use std::env;
use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use semver::Version;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ENTRIES: usize = 2048;
type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Deserialize)]
struct Frontmatter {
    name: String,
    description: String,
}

fn valid_slug(name: &str) -> bool {
    name.split('-').all(|part| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    })
}

fn entries(directory: &Path) -> Result<Vec<fs::DirEntry>> {
    let mut items = fs::read_dir(directory)?.collect::<io::Result<Vec<_>>>()?;
    items.sort_unstable_by_key(|entry| entry.file_name());
    Ok(items)
}

fn directory_name(entry: &fs::DirEntry, max_length: usize) -> Result<String> {
    let name = entry
        .file_name()
        .into_string()
        .map_err(|_| "目录名须为 UTF-8")?;
    if !entry.file_type()?.is_dir() || name.len() > max_length || !valid_slug(&name) {
        return Err(format!("无效的领域或技能目录：{}", entry.path().display()).into());
    }
    Ok(name)
}

fn validate_skill(directory: &Path, name: &str) -> Result<()> {
    let path = directory.join("SKILL.md");
    let metadata = fs::symlink_metadata(&path)?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_BYTES {
        return Err(format!("无效的技能入口：{}", path.display()).into());
    }
    let contents = fs::read_to_string(&path)?;
    let mut lines = contents.lines();
    if lines.next() != Some("---") {
        return Err(format!("缺少 YAML frontmatter：{}", path.display()).into());
    }
    let mut frontmatter = Vec::new();
    for line in lines {
        if line == "---" {
            let fields: Frontmatter = yaml_serde::from_str(&frontmatter.join("\n"))
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if fields.name != name
                || !(1..=1024).contains(&fields.description.trim().chars().count())
            {
                return Err(format!(
                    "name 须与目录名一致，description 须为 1 至 1024 字符：{}",
                    path.display()
                )
                .into());
            }
            return Ok(());
        }
        frontmatter.push(line);
    }
    Err(format!("缺少 YAML frontmatter 结束分隔符：{}", path.display()).into())
}

fn portable_component(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !(stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c.is_control() || "\\:<>\"|?*".contains(c))
}

struct Bundle {
    zip: ZipWriter<File>,
    seen: HashSet<String>,
    total: u64,
}

impl Bundle {
    fn add_skill(&mut self, directory: &Path, prefix: &str, root: bool) -> Result<()> {
        for entry in entries(directory)? {
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "资源名称须为 UTF-8")?;
            if name == ".DS_Store" {
                continue;
            }
            let archive_path = format!("{prefix}/{name}");
            if !portable_component(&name)
                || (name.eq_ignore_ascii_case("SKILL.md") && (!root || name != "SKILL.md"))
                || archive_path.len() > 1024
                || archive_path.split('/').count() > 32
                || !self.seen.insert(archive_path.to_lowercase())
                || self.seen.len() > MAX_ENTRIES
            {
                return Err(format!("无效或重复的技能资源：{archive_path}").into());
            }
            let kind = entry.file_type()?;
            if kind.is_dir() {
                if name.eq_ignore_ascii_case("SKILL.md") {
                    return Err(format!("技能入口须为文件：{archive_path}").into());
                }
                self.add_skill(&entry.path(), &archive_path, false)?;
            } else if kind.is_file() {
                let mut file = File::open(entry.path())?;
                let metadata = file.metadata()?;
                let size = metadata.len();
                if size > MAX_FILE_BYTES || self.total + size > MAX_TOTAL_BYTES {
                    return Err(format!("技能资源超出 rpi 包大小限制：{archive_path}").into());
                }
                let options =
                    SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
                #[cfg(unix)]
                let options = {
                    use std::os::unix::fs::PermissionsExt;
                    options.unix_permissions(metadata.permissions().mode() & 0o777)
                };
                self.zip.start_file(archive_path, options)?;
                if io::copy(&mut file, &mut self.zip)? != size {
                    return Err("打包时源文件大小发生变化".into());
                }
                self.total += size;
            } else {
                return Err(format!("技能资源须为普通文件或目录：{archive_path}").into());
            }
        }
        Ok(())
    }
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    let mut file = File::create(path)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    writeln!(file)?;
    Ok(())
}

fn build_release(source: &Path, tag: &str, version: &Version, output: &Path) -> Result<()> {
    if output.symlink_metadata().is_ok() {
        return Err(format!("输出目录已存在：{}", output.display()).into());
    }
    if !fs::symlink_metadata(source)?.is_dir() {
        return Err("skills 须为实体目录".into());
    }
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let staging = tempfile::tempdir_in(parent)?;
    let assets = staging.path().join("assets");
    fs::create_dir(&assets)?;
    let mut index = BTreeMap::new();
    let mut names = HashSet::new();
    for zone in entries(source)? {
        if zone.file_name() == ".DS_Store" {
            continue;
        }
        let name = directory_name(&zone, 53)?;
        if name == "index" || !name.as_bytes()[0].is_ascii_lowercase() || !portable_component(&name)
        {
            return Err(format!("无效的领域包名称：{name}").into());
        }
        let asset = format!("rpi-skills-{name}-{version}.zip");
        let archive = assets.join(&asset);
        let mut bundle = Bundle {
            zip: ZipWriter::new(File::create(&archive)?),
            seen: HashSet::from([String::new(), "skills".into(), "rpi-package.json".into()]),
            total: 0,
        };
        let mut skills = Vec::new();
        for skill in entries(&zone.path())? {
            if skill.file_name() == ".DS_Store" {
                continue;
            }
            let skill_name = directory_name(&skill, 64)?;
            if !portable_component(&skill_name) || !names.insert(skill_name.clone()) {
                return Err(format!("技能名无效或在仓库内重复：{skill_name}").into());
            }
            validate_skill(&skill.path(), &skill_name)?;
            let prefix = format!("skills/{skill_name}");
            bundle.seen.insert(prefix.clone());
            bundle.add_skill(&skill.path(), &prefix, true)?;
            skills.push(skill_name);
        }
        if skills.is_empty() {
            drop(bundle);
            fs::remove_file(&archive)?;
            continue;
        }
        let package_name = format!("rpi-skills-{name}");
        let package = json!({"schema_version": 1, "name": package_name, "version": version.to_string(), "agent": {"instructions": [], "tools": []}});
        let metadata = serde_json::to_vec_pretty(&package)?;
        if bundle.total + metadata.len() as u64 > MAX_TOTAL_BYTES {
            return Err("领域包总大小超出 rpi 限制".into());
        }
        bundle
            .zip
            .start_file("rpi-package.json", SimpleFileOptions::default())?;
        bundle.zip.write_all(&metadata)?;
        bundle.zip.finish()?;

        let bytes = fs::metadata(&archive)?.len();
        if bytes > MAX_FILE_BYTES {
            return Err(format!("领域包超过 rpi 压缩包大小限制：{asset}").into());
        }
        let mut hash = Sha256::new();
        io::copy(&mut File::open(&archive)?, &mut hash)?;
        let digest = format!("{:x}", hash.finalize());
        let manifest = format!("rpi-skills-{name}.json");
        let release = json!({"schema_version": 1, "name": name, "version": version.to_string(), "asset": asset, "bytes": bytes, "sha256": digest});
        write_json(&assets.join(&manifest), &release)?;
        index.insert(name, json!({"manifest": manifest, "skills": skills}));
    }
    if index.is_empty() {
        return Err("skills/ 至少需要一个技能才可发布".into());
    }
    write_json(
        &assets.join("index.json"),
        &json!({"schema_version": 1, "tag": tag, "zones": index}),
    )?;
    fs::rename(assets, output)?;
    println!("已生成 {} 个领域包：{}", index.len(), output.display());
    Ok(())
}

fn run() -> Result<()> {
    let arguments: Vec<_> = env::args().skip(1).collect();
    let [tag, output] = arguments.as_slice() else {
        return Err("用法：cargo run --locked -- <vX.Y.Z> <输出目录>".into());
    };
    let version = Version::parse(tag.strip_prefix('v').ok_or("版本须为 vX.Y.Z")?)?;
    if !version.pre.is_empty() || !version.build.is_empty() {
        return Err("版本须为 vX.Y.Z".into());
    }
    build_release(Path::new("skills"), tag, &version, &PathBuf::from(output))
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("构建失败：{error}");
            std::process::ExitCode::FAILURE
        }
    }
}
