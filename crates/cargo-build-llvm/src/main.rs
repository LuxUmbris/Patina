use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::{BTreeSet, HashMap};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Deserialize)]
struct Config {
    llvm: Llvm,
    #[serde(default)]
    features: HashMap<String, Feature>,
    #[serde(default)]
    build: Build,
    #[serde(default)]
    target: HashMap<String, TargetConfig>,
}

#[derive(Debug, Deserialize)]
struct Llvm {
    version: String,
    #[serde(default = "default_source")]
    source: String,
}

#[derive(Debug, Default, Deserialize)]
struct Feature {
    #[serde(default)]
    targets: Vec<String>,
    #[serde(default)]
    projects: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Build {
    #[serde(default)]
    default_features: Vec<String>,
    #[serde(default)]
    cmake_args: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct TargetConfig {
    cmake_toolchain_file: Option<PathBuf>,
    #[serde(default)]
    cmake_args: Vec<String>,
}

struct Options {
    config: PathBuf,
    source_override: Option<PathBuf>,
    dry_run: bool,
    llvm_only: bool,
    clean: bool,
    features: Vec<String>,
    no_default_features: bool,
    target: Option<String>,
    cargo_args: Vec<OsString>,
}

fn default_source() -> String {
    "https://github.com/llvm/llvm-project.git".into()
}

fn main() {
    if let Err(error) = run() {
        eprintln!("cargo-build-llvm: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut options = parse_args()?;
    if options.config == Path::new("LlvmBuild.toml") {
        options.config = env::current_dir()?.join(options.config);
    }
    let config_text = fs::read_to_string(&options.config)
        .with_context(|| format!("reading {}", options.config.display()))?;
    let config: Config = toml::from_str(&config_text)
        .with_context(|| format!("parsing {}", options.config.display()))?;
    let root = options
        .config
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .canonicalize()?;
    let target = match options.target.take() {
        Some(target) => target,
        None => cargo_config_target(&root)?.unwrap_or(host_triple()?),
    };

    let selected_features = select_features(&config, &options)?;
    let (targets, projects) = resolve_features(&config, &selected_features)?;
    if targets.is_empty() {
        bail!("at least one LLVM target feature must be selected");
    }

    let build_root = root.join("target/llvm");
    let source_dir = options
        .source_override
        .clone()
        .unwrap_or_else(|| build_root.join(format!("src-{}", config.llvm.version)));
    let build_dir = build_root.join(format!("build-{}-{target}", config.llvm.version));
    let prefix = build_root.join(format!("install-{}-{target}", config.llvm.version));
    let target_config = config.target.get(&target);
    let host = host_triple()?;
    if target != host
        && target_config
            .and_then(|target| target.cmake_toolchain_file.as_ref())
            .is_none()
    {
        bail!(
            "cross-building LLVM for {target} requires [target.\"{target}\"].cmake_toolchain_file in LlvmBuild.toml"
        );
    }
    let cmake_args = configure_args(
        &config,
        &targets,
        &projects,
        &prefix,
        &target,
        target_config,
        &root,
    );

    println!("LLVM {} for {target}", config.llvm.version);
    println!("LLVM backends: {}", targets.join(","));
    println!(
        "LLVM projects: {}",
        if projects.is_empty() {
            "(none)".into()
        } else {
            projects.join(",")
        }
    );
    println!("build directory: {}", build_dir.display());

    if options.dry_run {
        print_command(
            "git",
            &[
                "clone".into(),
                "--depth=1".into(),
                "--branch".into(),
                format!("llvmorg-{}", config.llvm.version).into(),
                config.llvm.source.clone().into(),
                source_dir.display().to_string().into(),
            ],
        );
        print_command("cmake", &cmake_args);
        print_command(
            "cmake --build",
            &[build_dir.display().to_string().into(), "--parallel".into()],
        );
        print_command("cmake --install", &[build_dir.display().to_string().into()]);
        if !options.llvm_only {
            print_command("cargo build", &options.cargo_args);
        }
        return Ok(());
    }

    if options.clean {
        for path in [&build_dir, &prefix] {
            if path.exists() {
                fs::remove_dir_all(path).with_context(|| format!("removing {}", path.display()))?;
            }
        }
    }
    if !source_dir.join("llvm/CMakeLists.txt").is_file() {
        if source_dir.exists() {
            bail!(
                "{} exists but is not an llvm-project source tree",
                source_dir.display()
            );
        }
        if let Some(parent) = source_dir.parent() {
            fs::create_dir_all(parent)?;
        }
        run_command(
            Command::new("git")
                .arg("clone")
                .arg("--depth=1")
                .arg("--branch")
                .arg(format!("llvmorg-{}", config.llvm.version))
                .arg(&config.llvm.source)
                .arg(&source_dir),
            "cloning llvm-project",
        )?;
    }

    fs::create_dir_all(&build_dir)?;
    let mut configure = Command::new("cmake");
    configure.args(&cmake_args).arg(source_dir.join("llvm"));
    run_command(&mut configure.current_dir(&build_dir), "configuring LLVM")?;
    run_command(
        Command::new("cmake")
            .arg("--build")
            .arg(&build_dir)
            .arg("--parallel"),
        "building LLVM/LLD",
    )?;
    run_command(
        Command::new("cmake").arg("--install").arg(&build_dir),
        "installing LLVM/LLD",
    )?;

    if !options.llvm_only {
        let prefix_env = format!(
            "LLVM_SYS_{}{}_PREFIX",
            llvm_major(&config.llvm.version)?,
            llvm_minor(&config.llvm.version)?
        );
        let mut cargo = Command::new("cargo");
        cargo
            .arg("build")
            .args(&options.cargo_args)
            .env(prefix_env, &prefix);
        if projects.iter().any(|project| project == "lld") {
            cargo.env("PATINA_LLD_LIB_DIR", prefix.join("lib"));
        }
        run_command(&mut cargo, "building Cargo package")?;
    }
    Ok(())
}

fn parse_args() -> Result<Options> {
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "build-llvm") {
        args.next();
    }
    let mut options = Options {
        config: PathBuf::from("LlvmBuild.toml"),
        source_override: None,
        dry_run: false,
        llvm_only: false,
        clean: false,
        features: Vec::new(),
        no_default_features: false,
        target: None,
        cargo_args: Vec::new(),
    };
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "--llvm-config" => {
                options.config = PathBuf::from(args.next().context("--llvm-config needs a path")?)
            }
            "--llvm-source" => {
                options.source_override = Some(PathBuf::from(
                    args.next().context("--llvm-source needs a path")?,
                ))
            }
            "--llvm-dry-run" => options.dry_run = true,
            "--llvm-only" => options.llvm_only = true,
            "--llvm-clean" => options.clean = true,
            "--no-default-features" => {
                options.no_default_features = true;
                options.cargo_args.push(arg);
            }
            "--features" | "-F" => {
                let value = args
                    .next()
                    .context("--features needs a comma-separated list")?;
                extend_features(&mut options.features, &value.to_string_lossy());
                options.cargo_args.push(arg);
                options.cargo_args.push(value);
            }
            "--target" | "--target-dir" | "-p" | "--package" | "--profile" | "--manifest-path" => {
                let value = args
                    .next()
                    .with_context(|| format!("{text} needs a value"))?;
                if text == "--target" {
                    options.target = Some(value.to_string_lossy().into_owned());
                }
                options.cargo_args.push(arg);
                options.cargo_args.push(value);
            }
            _ if text.starts_with("--target=") => {
                options.target = Some(text[9..].to_string());
                options.cargo_args.push(arg);
            }
            _ if text.starts_with("--features=") => {
                extend_features(&mut options.features, &text[11..]);
                options.cargo_args.push(arg);
            }
            "--help" | "-h" => {
                println!(
                    "cargo build-llvm [cargo build options] [--llvm-config PATH] [--llvm-source PATH] [--llvm-only] [--llvm-clean] [--llvm-dry-run]\nBuild static LLVM/LLD, then run cargo build. Features in LlvmBuild.toml select LLVM backends and projects."
                );
                std::process::exit(0);
            }
            _ => options.cargo_args.push(arg),
        }
    }
    Ok(options)
}

fn extend_features(features: &mut Vec<String>, value: &str) {
    features.extend(
        value
            .split(',')
            .filter(|feature| !feature.is_empty())
            .map(str::to_owned),
    );
}

fn select_features(config: &Config, options: &Options) -> Result<BTreeSet<String>> {
    let mut selected = BTreeSet::new();
    if options.cargo_args.iter().any(|arg| arg == "--all-features") {
        selected.extend(config.features.keys().cloned());
    } else if !options.no_default_features {
        selected.extend(config.build.default_features.iter().cloned());
    }
    selected.extend(options.features.iter().cloned());
    for feature in &selected {
        if !config.features.contains_key(feature) {
            bail!(
                "unknown LLVM feature `{feature}`; available: {}",
                config
                    .features
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
    Ok(selected)
}

fn resolve_features(
    config: &Config,
    selected: &BTreeSet<String>,
) -> Result<(Vec<String>, Vec<String>)> {
    let mut targets = BTreeSet::new();
    let mut projects = BTreeSet::new();
    for name in selected {
        let feature = config
            .features
            .get(name)
            .context("validated feature disappeared")?;
        targets.extend(feature.targets.iter().cloned());
        projects.extend(
            feature
                .projects
                .iter()
                .map(|project| project.to_ascii_lowercase()),
        );
    }
    Ok((
        targets.into_iter().collect(),
        projects.into_iter().collect(),
    ))
}

fn configure_args(
    config: &Config,
    targets: &[String],
    projects: &[String],
    prefix: &Path,
    target_triple: &str,
    target_config: Option<&TargetConfig>,
    project_root: &Path,
) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("-G"),
        OsString::from(if command_exists("ninja") {
            "Ninja"
        } else {
            "Unix Makefiles"
        }),
        format!("-DCMAKE_INSTALL_PREFIX={}", prefix.display()).into(),
        format!("-DLLVM_TARGETS_TO_BUILD={}", targets.join(";")).into(),
        format!("-DLLVM_DEFAULT_TARGET_TRIPLE={target_triple}").into(),
        format!("-DLLVM_ENABLE_PROJECTS={}", projects.join(";")).into(),
        "-DBUILD_SHARED_LIBS=OFF".into(),
        "-DLLVM_BUILD_LLVM_DYLIB=OFF".into(),
        "-DLLVM_LINK_LLVM_DYLIB=OFF".into(),
        "-DLLVM_ENABLE_RTTI=ON".into(),
        "-DLLVM_INCLUDE_TESTS=OFF".into(),
        "-DLLVM_INCLUDE_EXAMPLES=OFF".into(),
        "-DLLVM_INCLUDE_BENCHMARKS=OFF".into(),
        "-DLLVM_BUILD_TESTS=OFF".into(),
    ];
    if let Some(toolchain) = target_config.and_then(|target| target.cmake_toolchain_file.as_ref()) {
        let toolchain = if toolchain.is_absolute() {
            toolchain.clone()
        } else {
            project_root.join(toolchain)
        };
        args.push(format!("-DCMAKE_TOOLCHAIN_FILE={}", toolchain.display()).into());
    }
    args.extend(config.build.cmake_args.iter().map(OsString::from));
    if let Some(target_config) = target_config {
        args.extend(target_config.cmake_args.iter().map(OsString::from));
    }
    args
}

fn cargo_config_target(root: &Path) -> Result<Option<String>> {
    if let Ok(target) = env::var("CARGO_BUILD_TARGET") {
        return Ok(Some(target));
    }

    let cargo_home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")));
    let mut configs = Vec::new();
    if let Some(cargo_home) = cargo_home {
        configs.push(cargo_home.join("config"));
        configs.push(cargo_home.join("config.toml"));
    }
    configs.push(root.join(".cargo/config"));
    configs.push(root.join(".cargo/config.toml"));

    let mut target = None;
    for path in configs {
        if !path.is_file() {
            continue;
        }
        let text = fs::read_to_string(&path)
            .with_context(|| format!("reading Cargo configuration {}", path.display()))?;
        let config: toml::Value = toml::from_str(&text)
            .with_context(|| format!("parsing Cargo configuration {}", path.display()))?;
        let Some(value) = config.get("build").and_then(|build| build.get("target")) else {
            continue;
        };
        target = Some(match value {
            toml::Value::String(target) => target.clone(),
            toml::Value::Array(targets) if targets.len() == 1 => targets[0]
                .as_str()
                .context("Cargo build.target array must contain strings")?
                .to_owned(),
            toml::Value::Array(_) => {
                bail!("multiple Cargo build.target values are not supported; pass one --target")
            }
            _ => bail!("Cargo build.target must be a triple or a one-element array"),
        });
    }
    Ok(target)
}

fn host_triple() -> Result<String> {
    let output = Command::new("rustc")
        .arg("-vV")
        .output()
        .context("running rustc -vV")?;
    if !output.status.success() {
        bail!("rustc -vV failed");
    }
    let details = String::from_utf8(output.stdout)?;
    details
        .lines()
        .find_map(|line| line.strip_prefix("host: ").map(str::to_owned))
        .context("rustc -vV did not report a host triple")
}

fn llvm_major(version: &str) -> Result<&str> {
    version.split('.').next().context("invalid LLVM version")
}
fn llvm_minor(version: &str) -> Result<&str> {
    version
        .split('.')
        .nth(1)
        .context("LLVM version must be major.minor.patch")
}

fn command_exists(command: &str) -> bool {
    env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| env::split_paths(&paths).collect::<Vec<_>>())
        .any(|path| path.join(command).is_file())
}

fn print_command(program: &str, args: &[OsString]) {
    println!(
        "  {program} {}",
        args.iter()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    );
}

fn run_command(command: &mut Command, task: &str) -> Result<()> {
    eprintln!("running {task}: {command:?}");
    let status = command
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| format!("starting {task}"))?;
    if !status.success() {
        bail!("{task} failed with status {status}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_config() -> Config {
        toml::from_str(
            r#"
                [llvm]
                version = "23.1.6"

                [build]
                default_features = ["x86", "lld"]

                [features.x86]
                targets = ["X86"]

                [features.aarch64]
                targets = ["AArch64"]

                [features.lld]
                projects = ["lld"]
            "#,
        )
        .unwrap()
    }

    #[test]
    fn defaults_and_cli_features_select_backends_and_lld() {
        let config = sample_config();
        let options = Options {
            config: PathBuf::new(),
            source_override: None,
            dry_run: true,
            llvm_only: true,
            clean: false,
            features: vec!["aarch64".into()],
            no_default_features: false,
            target: None,
            cargo_args: Vec::new(),
        };

        let selected = select_features(&config, &options).unwrap();
        let (targets, projects) = resolve_features(&config, &selected).unwrap();
        assert_eq!(targets, ["AArch64", "X86"]);
        assert_eq!(projects, ["lld"]);
    }

    #[test]
    fn no_default_features_replaces_configured_defaults() {
        let config = sample_config();
        let options = Options {
            config: PathBuf::new(),
            source_override: None,
            dry_run: true,
            llvm_only: true,
            clean: false,
            features: vec!["aarch64".into()],
            no_default_features: true,
            target: None,
            cargo_args: Vec::new(),
        };

        let selected = select_features(&config, &options).unwrap();
        let (targets, projects) = resolve_features(&config, &selected).unwrap();
        assert_eq!(targets, ["AArch64"]);
        assert!(projects.is_empty());
    }
}
