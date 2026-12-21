use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;

fn first_frame(bytes: &[u8]) -> Option<IWICBitmapFrameDecode> {
    unsafe {
        _ = CoInitializeEx(None, COINIT_MULTITHREADED);

        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;

        factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?
            .GetFrame(0)
            .ok()
    }
}

pub fn decode_image(bytes: &[u8]) -> Option<image::RgbaImage> {
    unsafe {
        let source =
            WICConvertBitmapSource(&GUID_WICPixelFormat32bppRGBA, &first_frame(bytes)?).ok()?;
        let (mut width, mut height) = (0, 0);
        source.GetSize(&mut width, &mut height).ok()?;

        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        source
            .CopyPixels(std::ptr::null(), width * 4, &mut pixels)
            .ok()?;

        image::RgbaImage::from_raw(width, height, pixels).filter(|_| width > 0 && height > 0)
    }
}

pub fn pixel_size(bytes: &[u8]) -> Option<(u32, u32)> {
    unsafe {
        let (mut width, mut height) = (0, 0);
        first_frame(bytes)?.GetSize(&mut width, &mut height).ok()?;
        Some((width, height))
    }
}
