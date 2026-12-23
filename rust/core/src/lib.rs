//! Robot Framework XML processing, independent of the desktop runtime.
mod candidates;
mod excel;
pub mod live;
mod merge;
mod publish;
mod scan;
pub use excel::ExcelResult;
mod selection;
mod teardown;
mod xml;

pub use candidates::{Batch, Candidate, Issue, TestResult, load};
pub use publish::{Destination, OutputWriter, StagedFile};
pub use selection::{Conflict, time_label};
pub use xml::fingerprint;
pub mod report;
mod service;
pub use report::Options;
pub use service::MergeResult;
