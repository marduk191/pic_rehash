use image::{DynamicImage, ImageBuffer, Rgb, GenericImageView};
use piccloak::{adv, hashes, rng::Rng2};

fn hex(h: u64) -> String { format!("{h:042b}") }

// several representative images: regular pattern, noisy, photo-like smooth colors
fn img_regular() -> DynamicImage {
    ImageBuffer::from_fn(120, 90, |x, y| {
        let v = ((x / 3 + y / 2) % 250) as u8;
        Rgb([v, 255 - v, (x * y) as u8 % 251])
    })
    .into()
}
fn img_noisy() -> DynamicImage {
    let mut rng = Rng2::new(Some(42));
    ImageBuffer::from_fn(120, 90, |_, _| {
        Rgb([rng.range(0,255) as u8, rng.range(0,255) as u8, rng.range(0,255) as u8])
    })
    .into()
}
fn img_photoish() -> DynamicImage {
    // smooth blobs of saturated color (skin, sky, green) like a real photo
    ImageBuffer::from_fn(200, 150, |x, y| {
        let t = x as f64 / 200.0;
        let u = y as f64 / 150.0;
        let r = (128.0 + 120.0 * t).clamp(0.0, 255.0) as u8;
        let g = (90.0 + 120.0 * u).clamp(0.0, 255.0) as u8;
        let b = (180.0 - 140.0 * t).clamp(0.0, 255.0) as u8;
        Rgb([r, g, b])
    })
    .into()
}

fn run(name: &str, img: DynamicImage) {
    let base = hashes::hmeta(&img);
    let base_luma = hashes::downscale_luma(&img, 32);
    for s in [0.3, 0.5, 0.8, 1.0] {
        let mut rng = Rng2::new(Some(12));
        let out = adv::apply_adv("color_redist", &img, &mut rng, s);
        let new = hashes::hmeta(&out);
        let dc = hashes::hamming(base.c, new.c);
        let dp = hashes::hamming(base.p, new.p);
        let out_luma = hashes::downscale_luma(&out, 32);
        let drift: f64 = base_luma
            .iter()
            .zip(out_luma.iter())
            .map(|(x, y)| (x - y).abs())
            .sum::<f64>()
            / base_luma.len() as f64;
        println!(
            "{name} s={s}: colour {dc}b, pHash {dp}b, lowfreq drift {drift:.2}"
        );
    }
}

fn main() {
    run("regular ", img_regular());
    run("noisy   ", img_noisy());
    run("photoish", img_photoish());
    let b = hashes::hmeta(&img_photoish());
    println!("photoish base colour: {}", hex(b.c));
}
