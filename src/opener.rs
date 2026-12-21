//! Abre documentos de instrução do pacote no leitor do Windows.
//!
//! Ordem: 1) `notepad.exe` (Bloco de Notas, presente em todo Windows e que
//! abre `.md`, `.txt`, `.nfo`, `.rtf` sem associação); 2) o verbo padrão do
//! arquivo (`ShellExecuteW` "open"), se o usuário tem um editor associado
//! (Notepad++, VS Code, Mark Text…); 3) o "Abrir com…" do Windows
//! (`openas_rundll32`), que mostra a lista de programas para escolher o leitor.
//!
//! Nada aqui executa instaladores do pacote: só abre o documento de texto na
//! cópia temporária do pacote (o usuário vê o README/INSTALL como veio).

use anyhow::{Result, anyhow};

pub fn open_folder(path: &std::path::Path) -> Result<()> {
    anyhow::ensure!(path.is_dir(), "Pasta indisponível: {}", path.display());
    shell_open(path)
}

/// Abre `path` (arquivo de texto já extraído na pasta temporária do pacote).
pub fn open_instructions(path: &std::path::Path) -> Result<()> {
    anyhow::ensure!(
        path.is_file(),
        "O documento de instruções não está mais disponível neste pacote."
    );
    ensure_text_file(path)?;

    // 1) Notepad: o leitor simples garantido no Windows.
    let mut errs = Vec::new();
    if let Err(err) = spawn_notepad(path) {
        errs.push(format!("Notepad: {err:#}"));
        // 2) Associação padrão do arquivo ("Abrir").
        if let Err(err) = shell_open(path) {
            errs.push(format!("associação padrão: {err:#}"));
            // 3) "Abrir com…" do Windows (deixa o usuário escolher o programa).
            if let Err(err) = open_with(path) {
                errs.push(format!("Abrir com: {err:#}"));
                return Err(anyhow!(
                    "Não foi possível abrir {} ({}).",
                    path.display(),
                    errs.join("; ")
                ));
            }
        }
    }
    Ok(())
}

/// Só documentos de texto — nunca um `.bat`/`.exe`/`.dll` que por acaso esteja
/// sendo passado por engano.
fn ensure_text_file(path: &std::path::Path) -> Result<()> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    anyhow::ensure!(
        matches!(
            ext.as_str(),
            "md" | "markdown" | "txt" | "nfo" | "rtf" | "me" | "1st" | "text"
        ),
        "Arquivo não é um documento de texto: {}",
        path.display()
    );
    Ok(())
}

#[cfg(windows)]
fn spawn_notepad(path: &std::path::Path) -> Result<()> {
    let status = std::process::Command::new("notepad.exe").arg(path).spawn();
    match status {
        Ok(_) => Ok(()),
        Err(err) => Err(anyhow::Error::new(err)),
    }
}

#[cfg(not(windows))]
fn spawn_notepad(_path: &std::path::Path) -> Result<()> {
    Err(anyhow!("Notepad não disponível fora do Windows"))
}

#[cfg(windows)]
fn shell_open(path: &std::path::Path) -> Result<()> {
    // denota: abre com o programa padrão do Windows para a extensão.
    let path = path.to_path_buf();
    shell_verb(&path, "open")?;
    Ok(())
}

#[cfg(windows)]
fn open_with(path: &std::path::Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    // "Abrir com…" do Windows: o diálogo de escolha de programa (OpenWith.exe
    // do Windows 10/11, que aceita qualquer extensão). Se faltar, cai no
    // OpenAs_RunDLL (só extensões registradas).
    let detached = |cmd: &mut std::process::Command| {
        cmd.creation_flags(0x0000_0008) // DETACHED_PROCESS
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
    };
    let mut open_with = std::process::Command::new("OpenWith.exe");
    open_with.arg(path);
    detached(&mut open_with);
    let status = open_with.spawn().or_else(|_| {
        let mut rundll = std::process::Command::new("rundll32.exe");
        rundll.args(["shell32.dll,OpenAs_RunDLL"]).arg(path);
        detached(&mut rundll);
        rundll.spawn()
    });
    match status {
        Ok(_) => Ok(()),
        Err(err) => Err(anyhow::Error::new(err)),
    }
}

#[cfg(not(windows))]
fn open_with(_path: &std::path::Path) -> Result<()> {
    Err(anyhow!("Abrir com não disponível fora do Windows"))
}

#[cfg(windows)]
fn shell_verb(path: &std::path::Path, verb: &str) -> Result<isize> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut std::ffi::c_void,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> isize;
    }
    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }
    let verb_w = wide(OsStr::new(verb));
    let file_w = wide(path.as_os_str());
    // SW_SHOWNORMAL = 1
    let code = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb_w.as_ptr(),
            file_w.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    // > 32 = sucesso segundo a documentação do ShellExecute.
    if code > 32 {
        Ok(code)
    } else {
        Err(anyhow!(
            "ShellExecuteW retornou {code} para {}",
            path.display()
        ))
    }
}

#[cfg(not(windows))]
fn shell_verb(_path: &std::path::Path, _verb: &str) -> Result<isize> {
    Err(anyhow!("ShellExecuteW indisponível fora do Windows"))
}

#[cfg(not(windows))]
fn shell_open(_path: &std::path::Path) -> Result<()> {
    Err(anyhow!("Associação padrão indisponível fora do Windows"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_non_text_files() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("install.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        assert!(ensure_text_file(&exe).is_err());
        let md = dir.path().join("README.md");
        std::fs::write(&md, b"# x").unwrap();
        assert!(ensure_text_file(&md).is_ok());
        let missing = dir.path().join("INSTALL.txt");
        assert!(open_instructions(&missing).is_err());
    }
}
