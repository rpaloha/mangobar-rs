mod gamma;
mod solar;

use std::{env, error::Error, fs, io::Write, path::Path, process::Command};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const SERVICE: &str = "mango-kolory.service";

#[derive(Clone, Copy)]
enum Mode {
    Auto,
    Day,
    Night,
}

impl Mode {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "dzien" => Some(Self::Day),
            "noc" => Some(Self::Night),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Day => "dzien",
            Self::Night => "noc",
        }
    }

    fn temperature(self, latitude: f64, longitude: f64) -> u16 {
        match self {
            Self::Auto => solar::temperature(chrono::Utc::now(), latitude, longitude),
            Self::Day => 6500,
            Self::Night => 3500,
        }
    }
}

fn current_mode(path: &Path) -> Result<Mode> {
    match fs::read_to_string(path) {
        Ok(value) => Mode::parse(value.trim()).ok_or_else(|| "nieznany tryb kolorów".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Mode::Auto),
        Err(error) => Err(error.into()),
    }
}

fn coordinate(variable: &str, default: f64, limit: f64) -> Result<f64> {
    let value = match env::var(variable) {
        Ok(value) => value.parse::<f64>()?,
        Err(env::VarError::NotPresent) => default,
        Err(error) => return Err(error.into()),
    };
    if (-limit..=limit).contains(&value) {
        Ok(value)
    } else {
        Err(format!("{variable} musi mieścić się w zakresie od -{limit} do {limit}").into())
    }
}

fn run() -> Result<()> {
    let argument = env::args().nth(1).unwrap_or_else(|| "status".into());
    if matches!(argument.as_str(), "--help" | "-h") {
        println!("Użycie: mango-kolory [auto|dzien|noc|status]");
        return Ok(());
    }

    let runtime = env::var_os("XDG_RUNTIME_DIR").ok_or("brak XDG_RUNTIME_DIR")?;
    let path = Path::new(&runtime).join("mango-kolory.mode");
    match argument.as_str() {
        "--service" => gamma::run(
            current_mode(&path)?,
            coordinate("MANGO_KOLORY_LATITUDE", 53.3, 90.0)?,
            coordinate("MANGO_KOLORY_LONGITUDE", -6.3, 180.0)?,
            env::var("MANGO_KOLORY_OUTPUT")
                .ok()
                .filter(|name| !name.is_empty()),
        ),
        "status" => {
            println!("Tryb: {}", current_mode(&path)?.name());
            let status = Command::new("systemctl")
                .args(["--user", "is-active", SERVICE])
                .status()?;
            if !status.success() {
                return Err("usługa kolorów nie działa".into());
            }
            Ok(())
        }
        _ => {
            let mode = Mode::parse(&argument).ok_or("użyj: auto, dzien, noc lub status")?;
            let mut file = tempfile::NamedTempFile::new_in(&runtime)?;
            writeln!(file, "{}", mode.name())?;
            file.persist(path)?;
            let status = Command::new("systemctl")
                .args(["--user", "restart", SERVICE])
                .status()?;
            if !status.success() {
                return Err("nie udało się uruchomić usługi kolorów".into());
            }
            Ok(())
        }
    }
}

fn main() -> std::process::ExitCode {
    if let Err(error) = run() {
        eprintln!("mango-kolory: {error}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
