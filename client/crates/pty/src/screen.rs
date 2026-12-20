//! The output side of the local terminal. The remote program's bytes, the
//! predictions and sub's own status lines all pass through here, so they
//! never mix.

use std::io::{self, Write};
use std::time::{Duration, Instant};

use sub_wire::config::Predict;

use crate::predict::Predictor;

pub struct Screen<W> {
    out: W,
    /// `None` passes the output through untouched.
    predictor: Option<Predictor>,
}

impl<W: Write> Screen<W> {
    pub fn new(out: W, predict: Predict, (cols, rows): (u16, u16)) -> Self {
        let predictor = (predict != Predict::Never)
            .then(|| Predictor::new(predict == Predict::Always, cols.into(), rows.into()));
        Self { out, predictor }
    }

    /// Shows remote output.
    pub fn remote(&mut self, data: &[u8]) -> io::Result<()> {
        match &mut self.predictor {
            Some(predictor) => {
                let bytes = predictor.server(data, Instant::now());
                self.write(&bytes)
            }
            None => self.write(data),
        }
    }

    /// Draws what typing `chunk` will most likely show.
    pub fn typed(&mut self, chunk: &[u8]) -> io::Result<()> {
        self.predict(|predictor| predictor.key(chunk, Instant::now()))
    }

    /// Call this at [`Self::deadline`]: takes back predictions that the server
    /// did not confirm in time.
    pub fn tick(&mut self) -> io::Result<()> {
        self.predict(|predictor| predictor.tick(Instant::now()))
    }

    pub fn deadline(&self) -> Option<Instant> {
        let deadline = self.predictor.as_ref()?.deadline()?;
        Some(deadline + Duration::from_millis(1))
    }

    /// The local terminal changed size.
    pub fn resize(&mut self, (cols, rows): (u16, u16)) {
        if let Some(predictor) = &mut self.predictor {
            predictor.resize(cols.into(), rows.into());
        }
    }

    /// Writes a line of our own, which the remote program knows nothing of.
    pub fn status(&mut self, message: &str) -> io::Result<()> {
        self.predict(Predictor::lose_track)?;
        self.write(format!("\r\n\x1b[2m[sub2agent] {message}\x1b[0m\r\n").as_bytes())
    }

    fn predict(&mut self, act: impl FnOnce(&mut Predictor) -> Vec<u8>) -> io::Result<()> {
        let bytes = self.predictor.as_mut().map(act).unwrap_or_default();
        self.write(&bytes)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.out.write_all(bytes)?;
        self.out.flush()
    }
}
