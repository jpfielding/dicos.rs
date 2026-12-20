// Test-only CharLS 3 producer. Both interleaved modes consume pixel rows.
#include <charls/charls.hpp>
#include <iostream>
#include <vector>

template<typename T>
void encode(int bits, bool near) {
    charls::jpegls_encoder encoder;
    encoder.frame_info({13, 7, bits, 7});
    std::vector<char> output(encoder.estimated_destination_size());
    encoder.destination(output);
    int first = 0;
    int scan = 0;
    for (auto mode : {charls::interleave_mode::line, charls::interleave_mode::none,
                      charls::interleave_mode::sample}) {
        const int count = mode == charls::interleave_mode::none ? 1 : 3;
        std::vector<T> input;
        for (int pixel = 0; pixel < 13 * 7; ++pixel)
            for (int c = first; c < first + count; ++c)
                input.push_back(static_cast<T>((pixel * 40503 + c * 251) & ((1 << bits) - 1)));
        encoder.near_lossless(near ? scan : 0).interleave_mode(mode).encode_components(input, count);
        first += count;
        ++scan;
    }
    std::cout.write(output.data(), encoder.bytes_written());
}

int main(int argc, char** argv) {
    if (argc != 3) return 1;
    const int bits = std::stoi(argv[1]);
    if (bits == 8) encode<uint8_t>(bits, std::stoi(argv[2]) != 0);
    else encode<uint16_t>(bits, std::stoi(argv[2]) != 0);
    return !std::cout;
}
