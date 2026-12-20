// /fission: each step of /steps runs as a worker, the same model with messages of its own: a fixed prefix shared
// by every worker (the system text, the worker's role, the programmer expert, the tool definitions) and the step's
// task. The main chat gets a short report of each step, written from what hurairah saw itself (the files the step
// changed, its last check), and the reports go to .hurairah/Fission.md too. The engine only keeps the shared prefix
// and the main chat from being read again: a worker sees nothing of another one, because a server goes on from a
// cached state only when its tokens are the request's own.

// what the planner is told on top of its own instructions when the steps run as workers
pub const PLANNER_NOTE: &str = include_str!("../include/fission/planner.txt");

// the planner's instructions, with the part about each step's context when fission is on
pub fn planner(on: bool) -> String {
    let p = crate::experts::PLANNER.trim_end();
    if on {
        format!("{}\n\n{}", p, PLANNER_NOTE.trim())
    } else {
        p.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_planner_gets_the_context_part_only_with_fission_on() {
        assert_eq!(planner(false), crate::experts::PLANNER.trim_end());
        let on = planner(true);
        assert!(on.starts_with(crate::experts::PLANNER.trim_end()) && on.contains("give every step a context"), "{}", on);
    }
}
