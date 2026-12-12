/// Bounds-checked cursor over a byte slice. Every read advances `pos`
/// only on success, so a truncated blob fails the whole parse.
pub(super) struct Reader<'a> {
    pub(super) bytes: &'a [u8],
    pub(super) pos: usize,
}

impl<'a> Reader<'a> {
    pub(super) fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(len)?;
        let slice = self.bytes.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }

    pub(super) fn take_u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    pub(super) fn take_u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    pub(super) fn take_u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    pub(super) fn take_u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    pub(super) fn take_i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    pub(super) fn take_bytes(&mut self) -> Option<&'a [u8]> {
        let len = self.take_u32()? as usize;
        self.take(len)
    }

    #[expect(
        clippy::option_option,
        reason = "outer None is a read failure, inner None an absent record"
    )]
    pub(super) fn take_optional_bytes(&mut self) -> Option<Option<&'a [u8]>> {
        let len = self.take_u32()? as usize;
        if len == 0 { Some(None) } else { Some(Some(self.take(len)?)) }
    }

    pub(super) fn take_str(&mut self) -> Option<&'a str> {
        let len = self.take_u16()? as usize;
        std::str::from_utf8(self.take(len)?).ok()
    }
}
