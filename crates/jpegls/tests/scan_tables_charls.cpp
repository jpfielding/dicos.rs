// Test-only CharLS 3 peer. Return indices, table and independently encoded stream.
#include <charls/charls.hpp>
#include <iostream>
#include <iterator>
#include <vector>

int main() {
    const std::vector<char> input{std::istreambuf_iterator<char>{std::cin}, {}};
    charls::jpegls_decoder decoder;
    decoder.source(input).read_header();
    const auto pixels = decoder.decode<std::vector<char>>();
    if (decoder.mapping_table_count() != 1 || decoder.get_mapping_table_id(0) != 0 ||
        decoder.get_mapping_table_id(1) != 7 || decoder.get_mapping_table_id(2) != 0)
        return 1;
    const auto index = decoder.find_mapping_table_index(7);
    const auto info = decoder.get_mapping_table_info(index);
    if (info.table_id != 7 || info.entry_size != 3 || info.data_size != 768)
        return 2;
    std::vector<char> table(info.data_size);
    decoder.get_mapping_table_data(index, table);
    charls::jpegls_encoder encoder;
    encoder.frame_info(decoder.frame_info()).set_mapping_table_id(1, 7);
    std::vector<char> output(encoder.estimated_destination_size() + table.size() + 7);
    encoder.destination(output);
    const auto plane = pixels.size() / 3;
    encoder.encode_components(pixels.data(), plane, 1);
    encoder.write_mapping_table(7, 3, table);
    const auto size = encoder.encode_components(pixels.data() + plane, 2 * plane, 2);
    std::cout.write(pixels.data(), pixels.size());
    std::cout.write(table.data(), table.size());
    std::cout.write(output.data(), size);
}
