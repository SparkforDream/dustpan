//! 声明式规则表：什么目录算什么产物、能不能预选、删了怎么恢复。
//!
//! 规则的字段承担不同责任，别混：
//!
//! - `id` + `label`：报告里怎么叫它
//! - `inner`：产物目录**里面**必须有的文件（`.venv/pyvenv.cfg`）
//! - `parent_marker`：**父目录**（项目根）里必须有的文件（`target` 旁边的 `Cargo.toml`）
//! - `lockfiles`：**恢复命令**由锁文件决定，不由目录名决定
//!
//! ## 为什么区分 inner 和 parent_marker
//!
//! `target` 这个目录名在 Rust 和 Maven 项目里都出现。判据不在 `target/` 里面，
//! 而在它的父目录：父目录有 `Cargo.toml` 就是 Rust 的，有 `pom.xml` 就是 Maven 的。
//!
//! 反过来 `.venv` 的判据在**里面**（`pyvenv.cfg`），因为父目录叫什么都有可能。
//!
//! 我第一版把两者混成一个 `inner` 字段，写成了「Rust 的 target 里有 Cargo.toml」
//! ——那是错的，`Cargo.toml` 在项目根，不在 `target/` 里。测试直接抓到了这个错。
//!
//! ## 为什么 restore 必须查锁文件
//!
//! 「`node_modules` 恢复用 `npm ci`」是错的。真实项目里 pnpm / yarn / bun 都会
//! 生成 `node_modules`，恢复命令各不相同。查不到锁文件就返回 `None`，
//! 报告里显示"不确定"，而不是编一个出来。

use std::collections::HashMap;

/// 生态。同一类产物在不同生态里的处理方式不同。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ecosystem {
    Node,
    Python,
    Rust,
    Go,
    Dotnet,
    Jvm,
    Dart,
    Ruby,
    Php,
    Swift,
    Cmake,
    Unity,
    Unreal,
    Generic,
}

/// 一条产物规则。
#[derive(Debug, Clone)]
pub struct ArtifactRule {
    pub id: &'static str,
    pub label: &'static str,
    /// 产物目录名（精确匹配）。
    pub dir_name: &'static str,
    /// 产物目录**里面**必须存在的文件/目录。空表示不检查。
    ///
    /// 用于内容自证的产物：`.venv/pyvenv.cfg`、`Library/ProjectSettings`。
    pub inner: &'static str,
    /// **父目录**（项目根）里必须存在的文件。空表示不检查。
    ///
    /// 用于靠项目类型定性的产物：`target` 要靠 `Cargo.toml` / `pom.xml` 区分。
    /// 支持 `*.ext` 通配。
    pub parent_marker: &'static str,
    pub ecosystem: Ecosystem,
    /// 判据强到足以预选。
    pub high: bool,
}

const fn rule(
    id: &'static str,
    label: &'static str,
    dir_name: &'static str,
    inner: &'static str,
    parent_marker: &'static str,
    ecosystem: Ecosystem,
    high: bool,
) -> ArtifactRule {
    ArtifactRule {
        id,
        label,
        dir_name,
        inner,
        parent_marker,
        ecosystem,
        high,
    }
}

/// 内置产物规则。
///
/// 取舍原则：**宁少勿错**。每一条都必须有 `inner` 或 `parent_marker`，
/// 因为裸目录名太容易撞——`target` / `build` / `vendor` / `bin` / `obj`
/// 在好几种生态里都出现，光看名字必然误报。
pub const ARTIFACT_RULES: &[ArtifactRule] = &[
    // ---- Node ----
    // node_modules 不可能撞名，且它是「装出来的依赖」，删了重装即可
    rule("node-modules", "node_modules", "node_modules", "", "", Ecosystem::Node, true),
    rule("next-build", "Next.js 构建输出", ".next", "", "package.json", Ecosystem::Node, true),
    rule("nuxt-build", "Nuxt 构建输出", ".nuxt", "", "package.json", Ecosystem::Node, true),
    rule("svelte-build", "SvelteKit 构建输出", ".svelte-kit", "", "package.json", Ecosystem::Node, true),
    rule("turbo-cache", "Turborepo 缓存", ".turbo", "", "", Ecosystem::Node, true),
    rule("parcel-cache", "Parcel 缓存", ".parcel-cache", "", "", Ecosystem::Node, true),
    // ---- Python ----
    // venv 的判据在内部：pyvenv.cfg 是它唯一的身份证
    rule("python-venv", "虚拟环境", ".venv", "pyvenv.cfg", "", Ecosystem::Python, true),
    rule("python-venv-plain", "虚拟环境", "venv", "pyvenv.cfg", "", Ecosystem::Python, true),
    rule("python-pycache", "__pycache__", "__pycache__", "", "", Ecosystem::Python, false),
    rule("pytest-cache", "pytest 缓存", ".pytest_cache", "", "", Ecosystem::Python, false),
    rule("mypy-cache", "mypy 缓存", ".mypy_cache", "", "", Ecosystem::Python, false),
    rule("ruff-cache", "ruff 缓存", ".ruff_cache", "", "", Ecosystem::Python, false),
    rule("tox-env", "tox 环境", ".tox", "", "", Ecosystem::Python, false),
    // ---- Rust ----
    rule("rust-target", "Rust 构建产物", "target", "", "Cargo.toml", Ecosystem::Rust, true),
    // ---- Go ----
    rule("go-vendor", "Go 依赖副本", "vendor", "", "go.mod", Ecosystem::Go, false),
    // ---- .NET ----
    rule("dotnet-bin", ".NET 构建产物", "bin", "", "*.csproj", Ecosystem::Dotnet, false),
    rule("dotnet-obj", ".NET 中间产物", "obj", "", "*.csproj", Ecosystem::Dotnet, false),
    // ---- JVM ----
    rule("maven-target", "Maven 构建产物", "target", "", "pom.xml", Ecosystem::Jvm, true),
    rule("gradle-build", "Gradle 构建产物", "build", "", "build.gradle", Ecosystem::Jvm, false),
    rule("gradle-cache", "Gradle 缓存", ".gradle", "", "", Ecosystem::Jvm, false),
    // ---- 其它 ----
    rule("dart-tool", "Dart 工具缓存", ".dart_tool", "", "pubspec.yaml", Ecosystem::Dart, true),
    rule("ruby-vendor", "Bundler 安装目录", "vendor", "", "Gemfile", Ecosystem::Ruby, false),
    rule("php-vendor", "Composer 依赖", "vendor", "", "composer.json", Ecosystem::Php, true),
    rule("swift-build", "Swift 构建产物", ".build", "", "Package.swift", Ecosystem::Swift, true),
    rule("cmake-build", "CMake 构建产物", "build", "", "CMakeLists.txt", Ecosystem::Cmake, false),
    rule("unity-library", "Unity 缓存", "Library", "", "*.uproject", Ecosystem::Unity, true),
    rule("unity-obj", "Unity 中间产物", "Temp", "", "*.uproject", Ecosystem::Unity, false),
];

/// 项目标记文件 → 生态。判断「这是不是一个项目」只看这张表。
///
/// `.git` 也算，但它单独处理：有 `.git` 但没有任何清单文件的项目
/// （比如纯文档仓库）不该被当成可清理目标。
#[must_use]
pub fn project_markers() -> &'static [(&'static str, Ecosystem)] {
    &[
        ("package.json", Ecosystem::Node),
        ("pyproject.toml", Ecosystem::Python),
        ("setup.py", Ecosystem::Python),
        ("requirements.txt", Ecosystem::Python),
        ("Pipfile", Ecosystem::Python),
        ("Cargo.toml", Ecosystem::Rust),
        ("go.mod", Ecosystem::Go),
        ("pom.xml", Ecosystem::Jvm),
        ("build.gradle", Ecosystem::Jvm),
        ("build.gradle.kts", Ecosystem::Jvm),
        ("CMakeLists.txt", Ecosystem::Cmake),
        ("pubspec.yaml", Ecosystem::Dart),
        ("Gemfile", Ecosystem::Ruby),
        ("composer.json", Ecosystem::Php),
        ("Package.swift", Ecosystem::Swift),
        ("*.csproj", Ecosystem::Dotnet),
        ("*.sln", Ecosystem::Dotnet),
        ("*.uproject", Ecosystem::Unreal),
    ]
}

/// 锁文件 → 恢复命令。**这是 `restore` 的唯一来源。**
#[must_use]
pub fn restore_command(lockfile: &str) -> Option<&'static str> {
    Some(match lockfile {
        "pnpm-lock.yaml" => "pnpm install",
        "package-lock.json" | "npm-shrinkwrap.json" => "npm ci",
        "yarn.lock" => "yarn install",
        "bun.lockb" | "bun.lock" => "bun install",
        "poetry.lock" => "poetry install",
        "uv.lock" => "uv sync",
        "Pipfile.lock" => "pipenv install",
        "Cargo.lock" => "cargo build",
        "go.sum" => "go mod download",
        "composer.lock" => "composer install",
        "Gemfile.lock" => "bundle install",
        "packages.lock.json" => "dotnet restore",
        "pubspec.lock" => "dart pub get",
        "Package.resolved" => "swift package resolve",
        _ => return None,
    })
}

/// 该生态的常规命令。**不是**这个项目实际用的命令，只用于提示。
#[must_use]
pub fn ecosystem_hint(eco: Ecosystem) -> Option<&'static str> {
    Some(match eco {
        Ecosystem::Node => "npm install",
        Ecosystem::Python => "pip install -r requirements.txt",
        Ecosystem::Rust => "cargo build",
        Ecosystem::Go => "go mod download",
        Ecosystem::Dotnet => "dotnet restore",
        Ecosystem::Jvm => "mvn package",
        Ecosystem::Dart => "dart pub get",
        Ecosystem::Ruby => "bundle install",
        Ecosystem::Php => "composer install",
        Ecosystem::Swift => "swift package resolve",
        Ecosystem::Cmake => "cmake --build build",
        Ecosystem::Unity | Ecosystem::Unreal => "用编辑器重新打开项目",
        Ecosystem::Generic => return None,
    })
}

/// 名字匹配标记，支持 `*.ext` 通配。
fn marker_matches(marker: &str, children: &[String]) -> bool {
    if let Some(suffix) = marker.strip_prefix('*') {
        children
            .iter()
            .any(|c| c.ends_with(suffix) && c.len() > suffix.len())
    } else {
        children.iter().any(|c| c == marker)
    }
}

/// 父目录里有没有这个标记。`parent_marker` 用的就是这套匹配。
///
/// 单独导出是因为扫描层要用它判 `target` / `build` / `vendor` 到底是
/// 哪个生态的产物——判据在父目录，不在产物目录里面。
#[must_use]
pub fn parent_has(marker: &str, children: &[String]) -> bool {
    marker_matches(marker, children)
}

/// 扫一个目录的直接子项，判断它是不是项目，以及有哪些生态标记。
#[must_use]
pub fn detect_project(children: &[String]) -> Vec<(String, Ecosystem)> {
    project_markers()
        .iter()
        .filter(|(marker, _)| marker_matches(marker, children))
        .map(|(m, e)| ((*m).to_string(), *e))
        .collect()
}

/// 从目录子项里找出锁文件，返回恢复命令。
///
/// 多个锁文件同时存在时按 `ORDER` 取第一个。顺序不是随便定的：
/// 迁移期常见 pnpm-lock 和 package-lock 并存，此时项目实际用 pnpm，
/// 所以 pnpm 排前面。
#[must_use]
pub fn detect_restore(children: &[String]) -> Option<&'static str> {
    const ORDER: &[&str] = &[
        "pnpm-lock.yaml",
        "bun.lockb",
        "bun.lock",
        "yarn.lock",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "uv.lock",
        "poetry.lock",
        "Pipfile.lock",
        "Cargo.lock",
        "go.sum",
        "composer.lock",
        "Gemfile.lock",
        "packages.lock.json",
        "pubspec.lock",
        "Package.resolved",
    ];
    ORDER
        .iter()
        .find(|name| children.iter().any(|c| c == *name))
        .and_then(|name| restore_command(name))
}

/// 规则索引：按目录名分组，便于扫描时只比对相关规则。
#[must_use]
pub fn rules_by_dir() -> HashMap<&'static str, Vec<&'static ArtifactRule>> {
    let mut map: HashMap<&'static str, Vec<&'static ArtifactRule>> = HashMap::new();
    for r in ARTIFACT_RULES {
        map.entry(r.dir_name).or_default().push(r);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rule_has_inner_or_parent_marker() {
        // 判据来源：内部有身份证文件，或父目录有清单。
        // 例外只给「目录名本身就不可能撞」的那几个。
        const SELF_EVIDENT: &[&str] = &[
            "node_modules",
            ".turbo",
            ".parcel-cache",
            "__pycache__",
            ".pytest_cache",
            ".mypy_cache",
            ".ruff_cache",
            ".tox",
            ".gradle",
        ];
        for r in ARTIFACT_RULES {
            if SELF_EVIDENT.contains(&r.dir_name) {
                continue;
            }
            assert!(
                !r.inner.is_empty() || !r.parent_marker.is_empty(),
                "规则 {} 既没有 inner 也没有 parent_marker，光凭目录名 {} 会误报",
                r.id,
                r.dir_name
            );
        }
    }

    #[test]
    fn self_evident_names_really_are_unique() {
        // 反向守：列进 SELF_EVIDENT 的目录名不能同时在别的规则里被当成撞名目录
        const AMBIGUOUS: &[&str] = &["target", "build", "vendor", "bin", "obj", "Library", "Temp"];
        for r in ARTIFACT_RULES {
            if r.inner.is_empty() && r.parent_marker.is_empty() {
                assert!(
                    !AMBIGUOUS.contains(&r.dir_name),
                    "{} 用了撞名目录 {} 却没有判据",
                    r.id,
                    r.dir_name
                );
            }
        }
    }

    #[test]
    fn ambiguous_dir_names_have_parent_marker() {
        // target/build/vendor/bin/obj 在多个生态里出现，必须靠父目录区分
        for name in ["target", "vendor", "build", "bin", "obj"] {
            let rules: Vec<_> = ARTIFACT_RULES.iter().filter(|r| r.dir_name == name).collect();
            assert!(!rules.is_empty(), "{name} 应当有规则");
            for r in rules {
                assert!(
                    !r.parent_marker.is_empty(),
                    "{} 的目录名 {name} 撞名，必须有 parent_marker",
                    r.id
                );
            }
        }
    }

    #[test]
    fn venv_uses_inner_not_parent() {
        // venv 的判据在内部：pyvenv.cfg。父目录叫什么都有可能
        let venv_rules: Vec<_> = ARTIFACT_RULES
            .iter()
            .filter(|r| r.dir_name == ".venv" || r.dir_name == "venv")
            .collect();
        assert_eq!(venv_rules.len(), 2);
        for r in venv_rules {
            assert_eq!(r.inner, "pyvenv.cfg", "{} 必须查 pyvenv.cfg", r.id);
            assert!(r.parent_marker.is_empty(), "{} 不该依赖父目录", r.id);
        }
    }

    #[test]
    fn high_confidence_implies_restorable() {
        for r in ARTIFACT_RULES.iter().filter(|r| r.high) {
            assert!(
                ecosystem_hint(r.ecosystem).is_some(),
                "{} 标了 high 却给不出恢复提示",
                r.id
            );
        }
    }

    #[test]
    fn restore_commands_are_distinct_per_lockfile() {
        assert_eq!(restore_command("pnpm-lock.yaml"), Some("pnpm install"));
        assert_eq!(restore_command("package-lock.json"), Some("npm ci"));
        assert_eq!(restore_command("yarn.lock"), Some("yarn install"));
        assert_eq!(restore_command("uv.lock"), Some("uv sync"));
        assert_eq!(restore_command("unknown.lock"), None);
    }

    #[test]
    fn node_modules_restore_depends_on_lockfile() {
        let pnpm = detect_restore(&["package.json".into(), "pnpm-lock.yaml".into()]);
        let npm = detect_restore(&["package.json".into(), "package-lock.json".into()]);
        let yarn = detect_restore(&["package.json".into(), "yarn.lock".into()]);
        assert_eq!(pnpm, Some("pnpm install"));
        assert_eq!(npm, Some("npm ci"));
        assert_eq!(yarn, Some("yarn install"));
    }

    #[test]
    fn no_lockfile_means_no_restore() {
        assert_eq!(detect_restore(&["package.json".into()]), None);
    }

    #[test]
    fn lockfile_priority_prefers_pnpm() {
        let cmd = detect_restore(&["pnpm-lock.yaml".into(), "package-lock.json".into()]);
        assert_eq!(cmd, Some("pnpm install"));
    }

    #[test]
    fn detect_project_finds_markers() {
        let found = detect_project(&["package.json".into(), "src".into()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "package.json");
        assert_eq!(found[0].1, Ecosystem::Node);
    }

    #[test]
    fn detect_project_handles_wildcards() {
        let found = detect_project(&["app.csproj".into()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1, Ecosystem::Dotnet);
    }

    #[test]
    fn wildcard_requires_extension() {
        // "*.csproj" 不该匹配一个正好叫 .csproj 的文件
        assert!(detect_project(&[".csproj".into()]).is_empty());
    }

    #[test]
    fn detect_project_empty_for_plain_dir() {
        assert!(detect_project(&["src".into(), "docs".into()]).is_empty());
    }

    #[test]
    fn multiple_markers_all_reported() {
        // Tauri 项目同时有 package.json 和 Cargo.toml
        let found = detect_project(&["package.json".into(), "Cargo.toml".into()]);
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn rules_by_dir_groups_correctly() {
        let map = rules_by_dir();
        let target_rules = map.get("target").expect("target 应当有规则");
        assert!(target_rules.len() >= 2, "target 有 Rust 和 Maven 两种");
    }

    #[test]
    fn every_rule_id_is_unique() {
        let mut seen = std::collections::HashSet::new();
        for r in ARTIFACT_RULES {
            assert!(seen.insert(r.id), "规则 id {} 重复", r.id);
        }
    }
}
