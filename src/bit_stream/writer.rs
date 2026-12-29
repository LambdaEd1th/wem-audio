pub struct BitWriter {
    buffer: Vec<u8>,
    bit_buffer: u8,
    bits_stored: u8,
}

impl Default for BitWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl BitWriter {
    pub fn new() -> Self {
        Self {
            buffer: Vec::new(),
            bit_buffer: 0,
            bits_stored: 0,
        }
    }

    pub fn write_bits(&mut self, value: u32, count: u8) {
        debug_assert!(count <= 32);
        let bits = u64::from(value) & ((1_u64 << count) - 1);
        let mut packed = u64::from(self.bit_buffer) | (bits << self.bits_stored);
        self.bits_stored += count;
        while self.bits_stored >= 8 {
            self.buffer.push(packed as u8);
            packed >>= 8;
            self.bits_stored -= 8;
        }
        self.bit_buffer = packed as u8;
    }

    pub fn into_inner(mut self) -> Vec<u8> {
        if self.bits_stored > 0 {
            self.buffer.push(self.bit_buffer);
        }
        self.buffer
    }
}
