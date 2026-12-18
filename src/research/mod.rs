// Deep research: a long web search that reads whole pages, books, docs and repos, and stops when the answer
// is found and checked, or when an hour passes with nothing new learned.
// The code drives the loop, the clock and the context; the model only makes small choices and pulls facts
// out of one piece of text at a time. Everything lives on disk, so a book never has to fit in the context.

pub mod store;
pub mod url;
pub mod fetch;
pub mod html;
pub mod proc;
pub mod doc;
pub mod search;
pub mod repo;
pub mod clean;
pub mod chunk;
pub mod bm25;
pub mod steps;
pub mod todo;
pub mod topic;
pub mod run;
