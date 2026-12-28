use crate::asset::TexturePixelFormat;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// 12-byte KTX2 file identifier (`«KTX 20»\r\n\x1A\n`).
pub const KTX2_MAGIC: [u8; 12] = [
    0xAB, 0x4B, 0x54, 0x58, 0x20, 0x32, 0x30, 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
];

/// Fixed header (80 bytes) + mip level 0 index entry (24 bytes).
const KTX2_HEADER_AND_MIP0_LEN: usize = 104;

/// Parsed KTX2 file header and level-0 mip range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ktx2Header {
    pub vk_format: u32,
    pub width: u32,
    pub height: u32,
    pub level_count: u32,
    pub supercompression_scheme: u32,
    pub mip0_offset: u64,
    pub mip0_length: u64,
    pub mip0_uncompressed_length: u64,
}

impl Ktx2Header {
    /// Maps the KTX2 `vkFormat` to a supported `TexturePixelFormat`, if any.
    pub fn pixel_format(&self) -> Option<TexturePixelFormat> {
        vk_format_to_pixel_format(self.vk_format)
    }

    /// Returns true if mip level 0 can be uploaded directly to the GPU without supercompression decoding.
    pub fn is_directly_gpu_loadable(&self) -> bool {
        self.supercompression_scheme == 0
            && self.pixel_format().is_some()
            && self.mip0_length > 0
            && self.width > 0
            && self.height > 0
    }
}

/// Maps Vulkan `VkFormat` enum values commonly stored in KTX2 textures to `TexturePixelFormat`.
pub fn vk_format_to_pixel_format(vk_format: u32) -> Option<TexturePixelFormat> {
    match vk_format {
        // VK_FORMAT_R8G8B8A8_UNORM / VK_FORMAT_R8G8B8A8_SRGB
        37 | 43 => Some(TexturePixelFormat::Rgba8),
        // VK_FORMAT_BC1_RGB_UNORM_BLOCK / VK_FORMAT_BC1_RGBA_UNORM_BLOCK
        131 | 133 => Some(TexturePixelFormat::Bc1RgbaUnorm),
        // VK_FORMAT_BC1_RGB_SRGB_BLOCK / VK_FORMAT_BC1_RGBA_SRGB_BLOCK
        132 | 134 => Some(TexturePixelFormat::Bc1RgbaUnormSrgb),
        // VK_FORMAT_BC3_UNORM_BLOCK / VK_FORMAT_BC3_SRGB_BLOCK
        137 => Some(TexturePixelFormat::Bc3RgbaUnorm),
        138 => Some(TexturePixelFormat::Bc3RgbaUnormSrgb),
        // VK_FORMAT_BC4_UNORM_BLOCK
        139 => Some(TexturePixelFormat::Bc4RUnorm),
        // VK_FORMAT_BC5_UNORM_BLOCK (2-channel XY normal maps)
        141 => Some(TexturePixelFormat::Bc5RgUnorm),
        // VK_FORMAT_BC7_UNORM_BLOCK / VK_FORMAT_BC7_SRGB_BLOCK
        145 => Some(TexturePixelFormat::Bc7RgbaUnorm),
        146 => Some(TexturePixelFormat::Bc7RgbaUnormSrgb),
        _ => None,
    }
}

pub fn has_ktx2_magic(bytes: &[u8]) -> bool {
    bytes.len() >= KTX2_MAGIC.len() && bytes[..KTX2_MAGIC.len()] == KTX2_MAGIC
}

pub fn is_ktx2_path(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("ktx2"))
}

/// Parses the 80-byte KTX2 header and level-0 mip index entry from a byte slice.
pub fn parse_ktx2_header(bytes: &[u8]) -> Result<Ktx2Header, String> {
    if bytes.len() < KTX2_HEADER_AND_MIP0_LEN {
        return Err(format!(
            "KTX2 buffer too short ({} bytes, need at least {KTX2_HEADER_AND_MIP0_LEN})",
            bytes.len()
        ));
    }
    if !has_ktx2_magic(bytes) {
        return Err("invalid KTX2 magic header".to_string());
    }

    let read_u32 = |off: usize| -> u32 {
        u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
    };
    let read_u64 = |off: usize| -> u64 {
        u64::from_le_bytes([
            bytes[off],
            bytes[off + 1],
            bytes[off + 2],
            bytes[off + 3],
            bytes[off + 4],
            bytes[off + 5],
            bytes[off + 6],
            bytes[off + 7],
        ])
    };

    let vk_format = read_u32(12);
    let width = read_u32(20);
    let height = read_u32(24).max(1);
    let level_count = read_u32(40).max(1);
    let supercompression_scheme = read_u32(44);
    let mip0_offset = read_u64(80);
    let mip0_length = read_u64(88);
    let mip0_uncompressed_length = read_u64(96);

    if width == 0 {
        return Err("KTX2 pixelWidth is zero".to_string());
    }

    Ok(Ktx2Header {
        vk_format,
        width,
        height,
        level_count,
        supercompression_scheme,
        mip0_offset,
        mip0_length,
        mip0_uncompressed_length,
    })
}

/// Reads only the first 104 bytes of a `.ktx2` file to extract dimensions, format, and mip0 range.
pub fn read_ktx2_header_file(path: &Path) -> Result<Ktx2Header, String> {
    let mut file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut buf = [0u8; KTX2_HEADER_AND_MIP0_LEN];
    file.read_exact(&mut buf)
        .map_err(|e| format!("read KTX2 header {}: {e}", path.display()))?;
    parse_ktx2_header(&buf)
}

/// Reads mip level 0 payload directly from an uncompressed KTX2 file on disk.
pub fn read_ktx2_mip0_file(
    path: &Path,
) -> Result<(Ktx2Header, TexturePixelFormat, Vec<u8>), String> {
    let mut file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut hdr_buf = [0u8; KTX2_HEADER_AND_MIP0_LEN];
    file.read_exact(&mut hdr_buf)
        .map_err(|e| format!("read KTX2 header {}: {e}", path.display()))?;
    let header = parse_ktx2_header(&hdr_buf)?;
    let format = validate_direct_gpu_header(&header)?;

    let len = usize::try_from(header.mip0_length)
        .map_err(|_| "KTX2 mip0 length overflows usize".to_string())?;
    file.seek(SeekFrom::Start(header.mip0_offset))
        .map_err(|e| format!("seek KTX2 mip0 {}: {e}", path.display()))?;
    let mut data = vec![0u8; len];
    file.read_exact(&mut data)
        .map_err(|e| format!("read KTX2 mip0 {}: {e}", path.display()))?;
    Ok((header, format, data))
}

/// Extracts mip level 0 payload directly from an uncompressed KTX2 byte slice.
pub fn read_ktx2_mip0_bytes(
    bytes: &[u8],
) -> Result<(Ktx2Header, TexturePixelFormat, Vec<u8>), String> {
    let header = parse_ktx2_header(bytes)?;
    let format = validate_direct_gpu_header(&header)?;

    let start = usize::try_from(header.mip0_offset)
        .map_err(|_| "KTX2 mip0 offset overflows usize".to_string())?;
    let len = usize::try_from(header.mip0_length)
        .map_err(|_| "KTX2 mip0 length overflows usize".to_string())?;
    let end = start
        .checked_add(len)
        .ok_or_else(|| "KTX2 mip0 range overflow".to_string())?;
    if end > bytes.len() {
        return Err(format!(
            "KTX2 mip0 slice {start}..{end} exceeds buffer length {}",
            bytes.len()
        ));
    }
    Ok((header, format, bytes[start..end].to_vec()))
}

fn validate_direct_gpu_header(header: &Ktx2Header) -> Result<TexturePixelFormat, String> {
    if header.supercompression_scheme != 0 {
        return Err(format!(
            "unsupported KTX2 supercompression scheme {} (only uncompressed KTX2 is supported directly)",
            header.supercompression_scheme
        ));
    }
    let format = header.pixel_format().ok_or_else(|| {
        format!(
            "unsupported KTX2 vkFormat {} (supported: RGBA8, BC1, BC3, BC4, BC5, BC7)",
            header.vk_format
        )
    })?;
    let expected_min = format.mip0_byte_size(header.width, header.height);
    if header.mip0_length < expected_min {
        return Err(format!(
            "KTX2 mip0 payload too small ({} bytes < expected {} bytes for {}x{} {})",
            header.mip0_length,
            expected_min,
            header.width,
            header.height,
            format.label()
        ));
    }
    Ok(format)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_ktx2(
        vk_format: u32,
        w: u32,
        h: u32,
        supercomp: u32,
        mip0: &[u8],
    ) -> Vec<u8> {
        let mut buf = vec![0u8; KTX2_HEADER_AND_MIP0_LEN];
        buf[..12].copy_from_slice(&KTX2_MAGIC);
        buf[12..16].copy_from_slice(&vk_format.to_le_bytes());
        buf[16..20].copy_from_slice(&1u32.to_le_bytes()); // typeSize
        buf[20..24].copy_from_slice(&w.to_le_bytes());
        buf[24..28].copy_from_slice(&h.to_le_bytes());
        buf[36..40].copy_from_slice(&1u32.to_le_bytes()); // faceCount
        buf[40..44].copy_from_slice(&1u32.to_le_bytes()); // levelCount
        buf[44..48].copy_from_slice(&supercomp.to_le_bytes());
        let mip0_off = KTX2_HEADER_AND_MIP0_LEN as u64;
        let mip0_len = mip0.len() as u64;
        buf[80..88].copy_from_slice(&mip0_off.to_le_bytes());
        buf[88..96].copy_from_slice(&mip0_len.to_le_bytes());
        buf[96..104].copy_from_slice(&mip0_len.to_le_bytes());
        buf.extend_from_slice(mip0);
        buf
    }

    #[test]
    fn parses_bc7_and_bc5_ktx2_headers_and_mip0() {
        // 8x8 BC7 = 2x2 blocks * 16 bytes = 64 bytes
        let payload = vec![0x5Au8; 64];
        let bytes = build_synthetic_ktx2(146, 8, 8, 0, &payload);
        let (hdr, fmt, mip0) = read_ktx2_mip0_bytes(&bytes).expect("parse BC7 sRGB KTX2");
        assert_eq!(hdr.width, 8);
        assert_eq!(hdr.height, 8);
        assert_eq!(fmt, TexturePixelFormat::Bc7RgbaUnormSrgb);
        assert_eq!(mip0, payload);

        // 4x4 BC5 = 1 block * 16 bytes = 16 bytes
        let bc5_bytes = build_synthetic_ktx2(141, 4, 4, 0, &[0x80; 16]);
        let (_, bc5_fmt, _) = read_ktx2_mip0_bytes(&bc5_bytes).expect("parse BC5 KTX2");
        assert_eq!(bc5_fmt, TexturePixelFormat::Bc5RgUnorm);
        assert!(bc5_fmt.is_two_channel_normal());

        // Supercompressed KTX2 still parses header dimensions for CLI validation
        let zstd_bytes = build_synthetic_ktx2(145, 2048, 2048, 2, &[0u8; 32]);
        let zhdr = parse_ktx2_header(&zstd_bytes).expect("parse header");
        assert_eq!((zhdr.width, zhdr.height), (2048, 2048));
        assert!(!zhdr.is_directly_gpu_loadable());
        assert!(read_ktx2_mip0_bytes(&zstd_bytes).is_err());
    }
}
