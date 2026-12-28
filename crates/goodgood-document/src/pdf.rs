//! The PDF encoder.
//!
//! Not written yet; [`crate::encode`] with [`crate::Format::Pdf`] returns an
//! error until the layout and the PDF writer are in place.

use crate::{Document, Error, Notes};

pub fn encode(document: &Document) -> Result<(Vec<u8>, Notes), Error> {
    let _ = document;
    Err(Error::Pdf("not written yet".into()))
}
