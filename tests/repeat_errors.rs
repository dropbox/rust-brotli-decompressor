// What the reader and writer wrappers return when they are called again after
// a decoding error. The CustomIo tests also run with --no-default-features.
extern crate alloc_no_stdlib;
extern crate brotli_decompressor;

use alloc_no_stdlib::{Allocator, SliceWrapper, SliceWrapperMut};
use brotli_decompressor::{CustomRead, CustomWrite, DecompressorCustomIo, DecompressorWriterCustomIo};

// "hello\n"
const HELLO: &'static [u8] = b"\x8f\x02\x80\x68\x65\x6c\x6c\x6f\x0a\x03";
// Non-zero padding bits
const CORRUPT: &'static [u8] = b"\x0e";

struct Mem<T>(Vec<T>);
impl<T> Default for Mem<T> {
  fn default() -> Self { Mem(Vec::new()) }
}
impl<T> SliceWrapper<T> for Mem<T> {
  fn slice(&self) -> &[T] { &self.0 }
}
impl<T> SliceWrapperMut<T> for Mem<T> {
  fn slice_mut(&mut self) -> &mut [T] { &mut self.0 }
}
struct Alloc;
impl<T: Clone + Default> Allocator<T> for Alloc {
  type AllocatedMemory = Mem<T>;
  fn alloc_cell(&mut self, len: usize) -> Mem<T> { Mem(vec![T::default(); len]) }
  fn free_cell(&mut self, _data: Mem<T>) {}
}

#[derive(Clone, Debug, PartialEq)]
struct CloneErr(u8);
#[derive(Debug, PartialEq)]
struct OnceErr(u8);

// Returns one chunk per read, then Ok(0). An empty chunk is an early end.
struct Chunks(Vec<&'static [u8]>);
impl Chunks {
  fn next(&mut self, data: &mut [u8]) -> usize {
    if self.0.is_empty() {
      return 0;
    }
    let chunk = self.0.remove(0);
    data[..chunk.len()].copy_from_slice(chunk);
    chunk.len()
  }
}
impl<E> CustomRead<E> for Chunks {
  fn read(&mut self, data: &mut [u8]) -> Result<usize, E> { Ok(self.next(data)) }
}

struct Sink(Vec<u8>);
impl<E> CustomWrite<E> for Sink {
  fn write(&mut self, data: &[u8]) -> Result<usize, E> {
    self.0.extend_from_slice(data);
    Ok(data.len())
  }
  fn flush(&mut self) -> Result<(), E> { Ok(()) }
}

fn reader<E>(chunks: Vec<&'static [u8]>, err: E) -> DecompressorCustomIo<E, Chunks, Mem<u8>, Alloc, Alloc, Alloc> {
  DecompressorCustomIo::new(Chunks(chunks), Mem(vec![0; 64]), Alloc, Alloc, Alloc, err)
}
fn writer<E>(err: E) -> DecompressorWriterCustomIo<E, Sink, Mem<u8>, Alloc, Alloc, Alloc> {
  DecompressorWriterCustomIo::new(Sink(Vec::new()), Mem(vec![0; 64]), Alloc, Alloc, Alloc, err)
}

#[test]
fn custom_reader_repeats_a_clone_error() {
  let mut buf = [0u8; 16];
  let mut r = reader(vec![CORRUPT], CloneErr(7));
  r.repeat_errors();
  for _ in 0..3 {
    assert_eq!(r.read(&mut buf), Err(CloneErr(7)));
  }
}

#[test]
fn custom_reader_repeats_an_error_that_is_not_clone() {
  let mut buf = [0u8; 16];
  let mut r = reader(vec![CORRUPT], OnceErr(7));
  r.repeat_errors_with(|e| OnceErr(e.0));
  for _ in 0..3 {
    assert_eq!(r.read(&mut buf), Err(OnceErr(7)));
  }
}

#[test]
fn custom_io_returns_the_error_once_by_default() {
  let mut buf = [0u8; 16];
  let mut r = reader(vec![CORRUPT], OnceErr(7));
  assert_eq!(r.read(&mut buf), Err(OnceErr(7)));
  assert_eq!(r.read(&mut buf), Ok(0));

  let mut w = writer(OnceErr(7));
  assert_eq!(w.write(CORRUPT), Err(OnceErr(7)));
  assert_eq!(w.write(CORRUPT), Ok(0));
  assert_eq!(w.close(), Ok(()));
}

#[test]
fn custom_writer_repeats_a_clone_error() {
  let mut w = writer(CloneErr(7));
  w.repeat_errors();
  assert_eq!(w.write(CORRUPT), Err(CloneErr(7)));
  assert_eq!(w.write(CORRUPT), Err(CloneErr(7)));
  assert_eq!(w.close(), Err(CloneErr(7)));
  assert!(w.into_inner().is_err());
}

#[test]
fn custom_reader_resumes_after_an_early_end() {
  let mut buf = [0u8; 16];
  let mut r = reader(vec![&HELLO[..6], b"", b"", &HELLO[6..]], CloneErr(7));
  r.repeat_errors();
  assert_eq!(r.read(&mut buf), Ok(3));
  assert_eq!(r.read(&mut buf), Err(CloneErr(7)));
  assert_eq!(r.read(&mut buf), Err(CloneErr(7)));
  assert_eq!(r.read(&mut buf), Ok(3));
  assert_eq!(&buf[..3], b"lo\n");
  assert_eq!(r.read(&mut buf), Ok(0));
  assert_eq!(r.read(&mut buf), Ok(0));
}

#[test]
fn custom_writer_resumes_after_an_early_close() {
  let mut w = writer(CloneErr(7));
  w.repeat_errors();
  assert_eq!(w.write(&HELLO[..6]), Ok(6));
  assert_eq!(w.close(), Err(CloneErr(7)));
  assert_eq!(w.write(&HELLO[6..]), Ok(4));
  assert_eq!(w.close(), Ok(()));
  assert_eq!(w.into_inner().ok().unwrap().0, b"hello\n");
}

#[cfg(feature="std")]
mod std_io {
  use super::{Chunks, HELLO};
  use brotli_decompressor::Decompressor;
  use std::io::{self, ErrorKind, Read};

  impl Read for Chunks {
    fn read(&mut self, data: &mut [u8]) -> io::Result<usize> { Ok(self.next(data)) }
  }

  #[test]
  fn reader_resumes_after_an_early_end() {
    let mut buf = [0u8; 16];
    let mut r = Decompressor::new(Chunks(vec![&HELLO[..6], b"", b"", &HELLO[6..]]), 64);
    assert_eq!(r.read(&mut buf).unwrap(), 3);
    assert_eq!(r.read(&mut buf).unwrap_err().kind(), ErrorKind::InvalidData);
    assert_eq!(r.read(&mut buf).unwrap_err().kind(), ErrorKind::InvalidData);
    assert_eq!(r.read(&mut buf).unwrap(), 3);
    assert_eq!(&buf[..3], b"lo\n");
    assert_eq!(r.read(&mut buf).unwrap(), 0);
  }
}
