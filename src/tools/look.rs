// A look at a window or a page on a display the user does not see (include/look.sh), for the turns that test the work.
// Without it a model tries a program's own headless mode, gets a blank picture, and takes the machine for one that
// cannot show anything (a real run ended that way twice, with its page black on every machine). The script is offered
// only where the programs it needs are installed.

use std::sync::OnceLock;

pub const SCRIPT: &str = include_str!("../../include/look.sh");

// what a command's output says of a picture the script took: Some(true) when it is blank, None when it took none
pub fn blank(output: &str) -> Option<bool> {
    let at = output.rfind("\npicture: ")?;
    Some(output[at..].contains("NOTHING IS DRAWN"))
}

fn has(name: &str) -> bool {
    std::env::var_os("PATH").map(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file())).unwrap_or(false)
}

fn can() -> bool {
    (has("weston") && has("weston-screenshooter")) || (has("xvfb-run") && has("import"))
}

// the script's place, written there when it is not there as it is here; None where it could not run
fn path() -> Option<String> {
    static P: OnceLock<Option<String>> = OnceLock::new();
    P.get_or_init(|| {
        if !can() {
            return None;
        }
        let p = crate::session::home().join("look.sh");
        if std::fs::read_to_string(&p).ok().as_deref() != Some(SCRIPT) {
            std::fs::create_dir_all(p.parent()?).ok()?;
            std::fs::write(&p, SCRIPT).ok()?;
        }
        Some(p.display().to_string())
    })
    .clone()
}

// what the model is told of it ("" where it cannot run)
pub fn note() -> String {
    path().map(|p| note_for(&p)).unwrap_or_default()
}

pub fn note_for(path: &str) -> String {
    format!(
        "To see what a window or a page shows here, run `sh {0} OUT.png 4 PAGE` with the page's file or address as the user opens it (it finds the installed browser itself), or `sh {0} OUT.png 4 COMMAND ARGUMENTS` for a program: it opens it on a hidden display, takes a picture after 4 seconds (give more where the work needs longer to show), stops it, and prints the picture's main colours with the box each one fills, the picture as text, and the errors and console lines of the page or what the program printed. One colour means nothing was drawn: the work fails, and the lines it printed are where to look for the cause. Go by this report; measure single pixels only for what it leaves open. Do not use a program's own headless mode for this: it often draws nothing, and its blank picture says nothing about this machine.",
        path
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_says_when_nothing_is_drawn_and_leaves_nothing_running() {
        let sh = |c: &str| std::process::Command::new("sh").arg("-c").arg(c).output().unwrap();
        assert!(sh(&format!("sh -n {}/include/look.sh", env!("CARGO_MANIFEST_DIR"))).status.success());
        if !can() || !has("convert") {
            return; // needs a hidden display on this machine
        }
        let d = std::env::temp_dir().join(format!("hurairah-look-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // a program that shows no window: the picture is one colour, its output is in the report, the exit code says it
        let o = sh(&format!("cd {} && LOOK_AGAIN=1 sh {}/include/look.sh a.png 1 sh -c 'echo no window from me; sleep 20'", d.display(), env!("CARGO_MANIFEST_DIR")));
        let t = String::from_utf8_lossy(&o.stdout).to_string();
        assert!(t.contains("still running after 1 and again after 1 more seconds") && t.contains("1 colours") && t.contains("NOTHING IS DRAWN") && t.contains("program: no window from me"), "{}", t);
        assert_eq!(o.status.code(), Some(1));
        assert!(d.join("a.png").is_file());
        // a hidden display that does not come up the first time is started once more; twice, and the report says why
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|p| p.join("weston")).find(|p| p.is_file());
        if let Some(real) = real.filter(|_| has("weston-screenshooter")) {
            let fake = |body: String| {
                std::fs::create_dir_all(d.join("bin")).unwrap();
                std::fs::write(d.join("bin/weston"), format!("#!/bin/sh\n{}\n", body)).unwrap();
                sh(&format!("cd {0} && chmod +x bin/weston && PATH={0}/bin:$PATH LOOK_AGAIN=1 sh {1}/include/look.sh a.png 1 sleep 20", d.display(), env!("CARGO_MANIFEST_DIR")))
            };
            let o = fake(format!("[ -e {0}/once ] && exec {1} \"$@\"; : > {0}/once; exit 3", d.display(), real.display()));
            assert!(String::from_utf8_lossy(&o.stdout).contains("picture: "), "{:?}", o);
            let o = fake("echo no display; exit 3".into());
            let t = String::from_utf8_lossy(&o.stdout).to_string();
            assert!(t.contains("did not start (it ended with exit code 3)") && t.contains("no display"), "{}", t);
        }
        // a page's report: a file the browser refused, a file that is not there, its errors and console lines, each once,
        // and none of the browser's own (a stand-in browser that prints what a real one did)
        std::fs::write(d.join("p.html"), "").unwrap();
        std::fs::write(d.join("m.js"), "").unwrap();
        let log = |dir: &str| {
            format!(
                "[Child 1: Main Thread]: D/ScriptLoader ScriptLoadRequest (7a): Start Module Load (url = file://{0}/m.js)\n[Child 1: Main Thread]: D/ScriptLoader ScriptLoadRequest (7b): Start Classic Load (url = file://{0}/gone.js)\n[Child 1: Main Thread]: D/ScriptLoader ScriptLoadRequest (7b): Stream complete (url = file://{0}/gone.js)\nconsole.warn: RSLoader: x\nJavaScript error: resource:///a.mjs, line 1: x\nJavaScript error: file://{0}/p.html, line 3: TypeError: a.b is not a function\nJavaScript warning: , line 0: too many draws\nJavaScript warning: , line 0: too many draws\nconsole.log: \"made 3\"\n",
                dir
            )
        };
        let _ = std::fs::remove_file(d.join("bin/weston"));
        std::fs::create_dir_all(d.join("bin")).unwrap();
        std::fs::write(d.join("log"), log(&d.display().to_string())).unwrap();
        std::fs::write(d.join("bin/firefox"), format!("#!/bin/sh\ncat {}/log\nexec sleep 20\n", d.display())).unwrap();
        let o = sh(&format!("cd {0} && chmod +x bin/firefox && PATH={0}/bin:$PATH LOOK_AGAIN=1 sh {1}/include/look.sh a.png 1 p.html", d.display(), env!("CARGO_MANIFEST_DIR")));
        let t = String::from_utf8_lossy(&o.stdout).to_string();
        let said = t.split("the page said:\n").nth(1).unwrap_or_default();
        let f = format!("file://{}", d.display());
        assert!(said.starts_with(&format!("error: the browser did not load {}/m.js: a page opened from disk may not load a module file", f)), "{}", t);
        assert!(said.contains(&format!("error: there is no file {}/gone.js\n", d.display())) && said.contains(&format!("error: {}/p.html, line 3: TypeError: a.b is not a function\n", f)), "{}", t);
        assert!(said.matches("warning: too many draws").count() == 1 && said.contains("console.log: \"made 3\"") && !said.contains("RSLoader") && !said.contains("resource:"), "{}", t);
        // a page is told from a program: no browser has to be named, and a wrong name is said
        let o = sh(&format!("cd {} && sh {}/include/look.sh a.png 1 nosuchprogram x", d.display(), env!("CARGO_MANIFEST_DIR")));
        assert!(String::from_utf8_lossy(&o.stdout).contains("there is no program nosuchprogram"), "{:?}", o);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_last_picture_counts() {
        let (no, yes) = ("x\npicture: a.png, 9x9, 1 colours\nNOTHING IS DRAWN: the", "x\npicture: a.png, 9x9, 700 colours\n#000000");
        assert_eq!((blank(no), blank(yes), blank("ls")), (Some(true), Some(false), None));
        assert_eq!(blank(&format!("{}\n{}", no, yes)), Some(false));
    }

    #[test]
    fn the_note_names_the_script_and_no_topic() {
        let n = note_for("/h/look.sh");
        assert!(n.contains("sh /h/look.sh OUT.png 4 PAGE") && n.contains("sh /h/look.sh OUT.png 4 COMMAND") && n.contains("One colour means nothing was drawn"), "{}", n);
        assert!(note().is_empty() || can());
    }
}
