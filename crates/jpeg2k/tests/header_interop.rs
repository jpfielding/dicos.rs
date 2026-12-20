//! Independent comparison of main header geometry and coding defaults.
use jpeg2k::{read_header, ProgressionOrder};
use std::{fs, process::Command};

#[test]
fn openjpeg_signed_subsampled_header() {
    if std::env::var_os("DICOS_INTEROP").is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("dicos_j2k_header_{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let run = |name: &str, args: &[&str]| {
        let output = Command::new(name)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{name} {args:?}: {output:?}");
        output.stdout
    };
    fs::write(dir.join("source.raw"), [0u8; 2 * (38 * 32 + 2 * 19 * 16)]).unwrap();
    run(
        "opj_compress",
        &[
            "-i",
            "source.raw",
            "-F",
            "38,32,3,12,s@1x1:2x2:2x2",
            "-mct",
            "0",
            "-o",
            "source.j2k",
            "-n",
            "2",
            "-t",
            "16,20",
            "-b",
            "32,16",
            "-d",
            "5,7",
            "-T",
            "2,3",
            "-p",
            "RPCL",
            "-r",
            "8,1",
        ],
    );
    let dump = String::from_utf8(run("opj_dump", &["-i", "source.j2k"])).unwrap();
    let bytes = fs::read(dir.join("source.j2k")).unwrap();
    fs::remove_dir_all(dir).unwrap();

    let h = read_header(&bytes).unwrap();
    let lines: Vec<_> = dump.lines().map(str::trim).collect();
    let check = |line: String| assert!(lines.contains(&line.as_str()), "missing {line} in {dump}");
    let (x, y) = h.origin;
    check(format!("x0={x}, y0={y}"));
    check(format!("x1={}, y1={}", x + h.width, y + h.height));
    check(format!("tx0={}, ty0={}", h.tile_origin.0, h.tile_origin.1));
    check(format!("tdx={}, tdy={}", h.tile_width, h.tile_height));
    check(format!("tw={}, th={}", h.tiles_x, h.tiles_y));
    check(format!("numlayers={}", h.layers));
    check(format!("numresolutions={}", h.num_decomp_levels + 1));
    let (w, hgt) = h.code_block_size;
    assert!(w.is_power_of_two() && hgt.is_power_of_two());
    check(format!("cblkw=2^{}", w.ilog2()));
    check(format!("cblkh=2^{}", hgt.ilog2()));
    check(format!("prg={:#x}", h.progression as u8));
    assert_eq!(h.progression, ProgressionOrder::Rpcl);
    assert!(!h.high_throughput);
    check(format!("numcomps={}", h.components.len()));
    for (i, c) in h.components.iter().enumerate() {
        let start = lines
            .iter()
            .position(|&line| line == format!("component {i} {{"))
            .unwrap();
        assert_eq!(
            lines[start + 1],
            format!("dx={}, dy={}", c.x_rsiz, c.y_rsiz)
        );
        assert_eq!(lines[start + 2], format!("prec={}", c.precision));
        assert_eq!(lines[start + 3], format!("sgnd={}", u8::from(c.signed)));
    }
}
