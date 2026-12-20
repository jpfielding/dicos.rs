// Reference decoder used only by the opt-in CharLS interoperability test.
#include <charls/version.h>
#if CHARLS_VERSION_MAJOR >= 3
#include <charls/charls.hpp>
#else
#include <charls/charls_jpegls_decoder.h>
#include <charls/charls_jpegls_encoder.h>
#endif
#include <fstream>
#include <iostream>
#include <iterator>
#include <string>
#include <vector>

int main(int argc, char** argv) {
    if (argc == 6 && std::string(argv[1]) == "--estimate") {
        charls::jpegls_encoder encoder;
        encoder.frame_info({static_cast<uint32_t>(std::stoul(argv[2])), static_cast<uint32_t>(std::stoul(argv[3])),
                            std::stoi(argv[4]), std::stoi(argv[5])});
        std::cout << CHARLS_VERSION_MAJOR << ' ' << encoder.estimated_destination_size();
        return std::cout ? 0 : 4;
    }
    if (argc == 2 || (argc == 3 && std::string(argv[2]) == "--spiff")) {
        const int bits = std::stoi(argv[1]);
        const std::vector<uint16_t> samples{0, 1, 55, 1023, static_cast<uint16_t>((1u << bits) - 1)};
        charls::jpegls_encoder encoder;
        encoder.frame_info({5, 1, bits, 1}).encoding_options(
            charls::encoding_options::include_pc_parameters_jai | charls::encoding_options::even_destination_size);
        std::vector<unsigned char> bytes(encoder.estimated_destination_size());
        encoder.destination(bytes);
        if (argc == 3) {
            encoder.write_standard_spiff_header(charls::spiff_color_space::grayscale);
            encoder.write_spiff_entry(6, "abc", 3);
        }
        const auto size = encoder.encode(samples);
        std::cout.write(reinterpret_cast<const char*>(bytes.data()), size);
        return std::cout ? 0 : 4;
    }
    if (argc != 3 && argc != 4 && argc != 5) return 2;
    try {
        std::ifstream input(argv[1], std::ios::binary);
        if (!input) return 3;
        const std::vector<unsigned char> source{std::istreambuf_iterator<char>{input}, {}};
        if (argc == 5) {
            charls::jpegls_encoder encoder;
            encoder.frame_info({7, 5, 8, 3}).interleave_mode(static_cast<charls::interleave_mode>(std::stoi(argv[3])));
            std::vector<unsigned char> bytes(encoder.estimated_destination_size());
            encoder.destination(bytes);
            const auto size = encoder.encode(source, std::stoul(argv[4]));
            std::ofstream output(argv[2], std::ios::binary);
            output.write(reinterpret_cast<const char*>(bytes.data()), size);
            return output ? 0 : 4;
        }
        std::vector<unsigned char> pixels;
        if (argc == 4) {
            std::ofstream metadata(argv[3], std::ios::binary);
            charls::jpegls_decoder decoder;
            decoder.at_comment([&](const void* data, size_t size) {
                metadata.put(static_cast<char>(0xfe)).write(static_cast<const char*>(data), size);
            });
            decoder.at_application_data([&](int32_t id, const void* data, size_t size) {
                metadata.put(static_cast<char>(0xe0 + id)).write(static_cast<const char*>(data), size);
            });
            decoder.source(source).read_header();
            pixels = decoder.decode<std::vector<unsigned char>>();
            if (!metadata) return 5;
        } else {
            charls::jpegls_decoder::decode(source, pixels);
        }
        std::ofstream output(argv[2], std::ios::binary);
        output.write(reinterpret_cast<const char*>(pixels.data()), pixels.size());
        return output ? 0 : 4;
    } catch (const std::exception& error) {
        std::cerr << error.what() << '\n';
        return 1;
    }
}
