# rpi-skills

面向 pi-rust 的技能仓库。每个领域发布一个 ZIP，内含该领域的技能和原生 `rpi-package.json`。每个 ZIP 对应一份发布清单，`index.json` 列出领域和技能的对应关系。

| 领域 | 示例技能 |
| --- | --- |
| `rpi-work` | `desktop-plugin-authoring` |
| `rust` | `rust-borrow-triage`、`rust-error-handling` |

## 从本地仓库安装技能

在目标项目目录运行以下命令。把 `/path/to/rpi-skills` 换成仓库的本地路径。该示例需要支持 `skills` 子命令的 rpi 版本。使用 `skill` 子命令的版本，将示例中的 `rpi skills` 改为 `rpi skill`。

```bash
rpi skills install rust-borrow-triage \
  --path /path/to/rpi-skills/skills/rust/rust-borrow-triage \
  --scope project
```

用 `rpi skills list --scope project` 查看安装结果。要安装给本机所有项目使用，将 `--scope project` 改为 `--scope global`。

## 下载一个领域包

从 [GitHub Releases](https://github.com/pi-rust/rpi-skills/releases) 的 `index.json` 确认技能所在的领域。下面以 Rust 领域和 `v0.1.0` 为例。命令适用于 macOS 和 Linux，在目标项目目录中运行。

```bash
release=https://github.com/pi-rust/rpi-skills/releases/download/v0.1.0
zone=rust
version=0.1.0
asset="rpi-skills-$zone-$version.zip"
work=$(mktemp -d "${TMPDIR:-/tmp}/rpi-skills.XXXXXX")
work=$(cd "$work" && pwd -P)

(
  set -eu
  cd "$work"
  curl -fsSL "$release/rpi-skills-$zone.json" -o manifest.json
  jq -e --arg asset "$asset" '.asset == $asset' manifest.json >/dev/null
  digest=$(jq -er '.sha256 | select(test("^[0-9a-f]{64}$"))' manifest.json)
  curl -fsSL "$release/$asset" -o "$asset"
  printf '%s  %s\n' "$digest" "$asset" | shasum -a 256 -c
) && printf '已校验 %s\n' "$work/$asset"
```

下载和校验成功后，按需要选择下面一种安装方式。

### 安装单个技能

```bash
skill=rust-borrow-triage
unzip -oq "$work/$asset" "skills/$skill/*" -d "$work" &&
  rpi skills install "$skill" --path "$work/skills/$skill" --scope project --version "$version"
```

### 安装领域下的全部技能

本地安装命令每次接收一个包含 `SKILL.md` 的目录。解压领域包后，用同一个命令逐个安装。

```bash
(
  set -eu
  unzip -oq "$work/$asset" 'skills/*' -d "$work"
  for directory in "$work"/skills/*/; do
    skill=$(basename "$directory")
    rpi skills install "$skill" --path "$directory" --scope project --version "$version"
  done
)
```

`--scope project` 将技能安装到当前项目，`--scope global` 将技能安装到全局作用域。下次启动 rpi 时发现已安装的技能。用 `rpi skills list --scope project` 查看项目安装结果。

支持已发布包的 pi-rust 也可以用一条命令把整个领域注册为全局包：`rpi package install rpi-skills-rust --manifest "$release/rpi-skills-rust.json"`。这类安装通过会话资源配置的 `main_package` 选择，适合按包启用技能的会话。

## 添加技能

```text
skills/<领域>/<技能名>/
├── SKILL.md
└── references/   # 可选
```

领域目录和技能名使用小写字母、数字和连字符。`SKILL.md` 的 YAML frontmatter 必须包含 `name` 和 `description`。`name` 与目录名一致，且在仓库内唯一。技能的脚本和参考资料放在自己的目录内，使用相对路径引用，以便单独安装。

仓库的 `.rpi/settings.json` 将 `./skills` 配置为技能目录。维护者可以在仓库根目录运行 `rpi --project-only` 查看示例。

## 构建与发布

在仓库根目录使用 Rust 工具链构建。

```bash
cargo run --locked -- v0.1.0 dist
```

PR 运行校验和打包。每次推送 `main` 后，GitHub Actions 以该提交在 `main` 第一父链上的序号生成 `v0.1.x`，并发布同版本的各领域 ZIP、清单和 `index.json`。首个版本是 `v0.1.0`。

GitHub Release 验证通过后，工作流将同一批文件镜像到 RustFS。CDN 路径为 `https://assets.bigfisharc.cn/rpi-skills/releases/<标签>/`，可用它替换上面示例中的 `release`。流水线逐个下载 CDN 文件核对 SHA-256，最后验证索引。

镜像需要仓库可用的 Actions secrets `RPI_RUSTFS_ENDPOINT`、`RPI_RUSTFS_BUCKET`、`RPI_RUSTFS_ACCESS_KEY` 和 `RPI_RUSTFS_SECRET_KEY`。可用 `RPI_CDN_BASE_URL` 覆盖 CDN 域名。配置补齐后，可重跑失败的镜像任务，沿用同一个 GitHub Release。
