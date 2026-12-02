use std::ffi::c_void;
use std::io::{self, Read, Seek, SeekFrom};

pub type ReadAt = unsafe extern "C" fn(*mut c_void, u64, *mut u8, usize) -> isize;

pub struct Member {
    pub context: *mut c_void,
    pub read_at: ReadAt,
    pub length: u64,
    pub position: u64,
}

impl Read for Member {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let size = (self.length - self.position).min(buf.len() as u64) as usize;
        if size == 0 {
            return Ok(0);
        }
        // The host retains its context until close and may return a short read.
        let n = unsafe { (self.read_at)(self.context, self.position, buf.as_mut_ptr(), size) };
        if n < 0 || n as usize > size {
            return Err(io::Error::other("asset range read failed"));
        }
        self.position += n as u64;
        Ok(n as usize)
    }
}

impl Seek for Member {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let pos = match from {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.position.checked_add_signed(n),
            SeekFrom::End(n) => self.length.checked_add_signed(n),
        };
        self.position = pos
            .filter(|&p| p <= self.length)
            .ok_or_else(|| io::Error::other("seek outside asset member"))?;
        Ok(self.position)
    }
}
