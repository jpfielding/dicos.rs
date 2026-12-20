// Test-only TurboJPEG 3 peer for the generated 17x13 RGB lossless frame.
#include <cstdio>
#include <cstdlib>
#include <turbojpeg.h>

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    unsigned char jpeg[65536], pixels[17 * 13 * 3];
    const size_t len = std::fread(jpeg, 1, sizeof(jpeg), stdin);
    tjhandle decoder = tj3Init(TJINIT_DECOMPRESS);
    if (!decoder || !len || !std::feof(stdin)) return 3;
    if (tj3Set(decoder, TJPARAM_MAXPIXELS, std::atoi(argv[1]))) return 4;
    int status = tj3DecompressHeader(decoder, jpeg, len);
    if (!status) {
        if (tj3Get(decoder, TJPARAM_JPEGWIDTH) != 17 ||
            tj3Get(decoder, TJPARAM_JPEGHEIGHT) != 13 ||
            !tj3Get(decoder, TJPARAM_LOSSLESS)) return 5;
        status = tj3Decompress8(decoder, jpeg, len, pixels, 0, TJPF_RGB);
    }
    if (status) std::fprintf(stderr, "%s\n", tj3GetErrorStr(decoder));
    else std::fwrite(pixels, 1, sizeof(pixels), stdout);
    tj3Destroy(decoder);
    return status ? 1 : 0;
}
