use std::io::{self, IsTerminal};
use std::path::Path;

use crate::error::{AppError, Result};
use crate::services::config::reset_credentials_in_file;

pub fn reset_password(
    config_path: &Path,
    username: Option<&str>,
    password: Option<String>,
) -> Result<()> {
    let password = match password {
        Some(password) => password,
        None => read_password()?,
    };
    reset_credentials_in_file(config_path, username, &password)?;
    println!(
        "Administrator credentials updated in {}. Restart ZTVRUI if it is running.",
        config_path.display()
    );
    Ok(())
}

fn read_password() -> Result<String> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        let password = rpassword::prompt_password("New password: ")?;
        if password != rpassword::prompt_password("Confirm password: ")? {
            return Err(AppError::BadRequest("Passwords do not match".to_string()));
        }
        Ok(password)
    } else {
        let mut password = String::new();
        stdin.read_line(&mut password)?;
        password.truncate(password.trim_end_matches(['\r', '\n']).len());
        Ok(password)
    }
}
