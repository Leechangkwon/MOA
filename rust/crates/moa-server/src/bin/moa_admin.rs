use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;

use moa_core::security::{hash_argon2id_password, random_hex_token, validate_username};
use moa_core::AppConfig;
use moa_db::Database;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mut env_file = std::env::var("MOA_ENV_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(".env"));
    let mut username = String::from("admin01");
    let mut display_name = String::from("관리자");
    let mut creds_path = PathBuf::from("/etc/tbox-v2/local-m1-seed.txt");

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--env-file" => {
                if let Some(v) = args.next() {
                    env_file = PathBuf::from(v);
                }
            }
            "--username" => {
                if let Some(v) = args.next() {
                    username = v;
                }
            }
            "--display-name" => {
                if let Some(v) = args.next() {
                    display_name = v;
                }
            }
            "--write-credentials" => {
                if let Some(v) = args.next() {
                    creds_path = PathBuf::from(v);
                }
            }
            other => {
                eprintln!("Unknown option: {other}");
                std::process::exit(2);
            }
        }
    }

    if !validate_username(&username) {
        eprintln!("Invalid username format");
        std::process::exit(2);
    }

    let config = match AppConfig::load_from_file(&env_file) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Failed to load env file {}: {e}", env_file.display());
            std::process::exit(1);
        }
    };

    let db = match Database::connect_lazy(&config) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Failed to initialize DB pool: {e}");
            std::process::exit(1);
        }
    };

    let password = random_hex_token(12);
    let password_hash = match hash_argon2id_password(&password) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("Failed to hash password: {e}");
            std::process::exit(1);
        }
    };

    match db
        .ensure_admin_user(&username, &display_name, &password_hash)
        .await
    {
        Ok((id, false)) => {
            println!("Admin user '{username}' already exists (id={id}); credentials unchanged.");
        }
        Ok((id, true)) => {
            if let Some(parent) = creds_path.parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    eprintln!("Created user id={id} but failed to create directory {}: {e}", parent.display());
                    std::process::exit(1);
                }
            }

            let mut file = match write_secret_file(&creds_path) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("Created user id={id} but failed to open {}: {e}", creds_path.display());
                    std::process::exit(1);
                }
            };

            if let Err(e) = writeln!(file, "username={username}\npassword={password}") {
                eprintln!("Created user id={id} but failed writing {}: {e}", creds_path.display());
                std::process::exit(1);
            }

            println!(
                "Created Admin user '{username}' (id={id}); credentials written to {}",
                creds_path.display()
            );
        }
        Err(e) => {
            eprintln!("Database error while ensuring admin user: {e}");
            std::process::exit(1);
        }
    }
}

fn write_secret_file(path: &PathBuf) -> std::io::Result<std::fs::File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}
