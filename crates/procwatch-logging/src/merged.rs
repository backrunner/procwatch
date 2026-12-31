use std::{
    pin::Pin,
    task::{Context, Poll},
};

use tokio::io::{AsyncRead, ReadBuf};

/// Feed stdout and stderr into one writer so rotation has a single file owner.
pub fn merge_readers<A: AsyncRead + Unpin, B: AsyncRead + Unpin>(
    left: A,
    right: B,
) -> impl AsyncRead + Unpin {
    MergedReader {
        left: Some(left),
        right: Some(right),
        left_first: true,
    }
}

struct MergedReader<A, B> {
    left: Option<A>,
    right: Option<B>,
    left_first: bool,
}

fn poll_reader<R: AsyncRead + Unpin>(
    reader: &mut Option<R>,
    cx: &mut Context<'_>,
    buf: &mut ReadBuf<'_>,
) -> Poll<std::io::Result<()>> {
    let Some(stream) = reader else {
        return Poll::Pending;
    };
    let before = buf.filled().len();
    match Pin::new(stream).poll_read(cx, buf) {
        Poll::Ready(Ok(())) if buf.filled().len() == before => {
            *reader = None;
            Poll::Pending
        }
        result => result,
    }
}

impl<A: AsyncRead + Unpin, B: AsyncRead + Unpin> AsyncRead for MergedReader<A, B> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        let this = self.get_mut();
        let first = if this.left_first {
            poll_reader(&mut this.left, cx, buf)
        } else {
            poll_reader(&mut this.right, cx, buf)
        };
        if first.is_ready() {
            this.left_first = !this.left_first;
            return first;
        }
        let second = if this.left_first {
            poll_reader(&mut this.right, cx, buf)
        } else {
            poll_reader(&mut this.left, cx, buf)
        };
        if second.is_ready() {
            this.left_first = !this.left_first;
            return second;
        }
        if this.left.is_none() && this.right.is_none() {
            Poll::Ready(Ok(()))
        } else {
            Poll::Pending
        }
    }
}
