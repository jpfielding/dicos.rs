// Test-only libjpeg-turbo reference. Emit unpadded native planes in SOF order.
#include <cstdio>
#include <vector>
#include <jpeglib.h>

template<class Sample>
int read_planes(jpeg_decompress_struct &jpeg,
                JDIMENSION (*read)(j_decompress_ptr, Sample ***, JDIMENSION)) {
    const JDIMENSION lines = jpeg.max_v_samp_factor * DCTSIZE;
    const int count = jpeg.num_components;
    std::vector<std::vector<Sample>> data(count);
    std::vector<std::vector<Sample *>> rows(count);
    std::vector<Sample **> planes(count);
    for (int i = 0; i < count; ++i) {
        const auto &c = jpeg.comp_info[i];
        const size_t stride = c.width_in_blocks * DCTSIZE;
        rows[i].resize(jpeg.total_iMCU_rows * c.v_samp_factor * DCTSIZE);
        data[i].resize(rows[i].size() * stride);
        for (size_t y = 0; y < rows[i].size(); ++y)
            rows[i][y] = data[i].data() + y * stride;
    }
    for (JDIMENSION m = 0; m < jpeg.total_iMCU_rows; ++m) {
        for (int i = 0; i < count; ++i)
            planes[i] = rows[i].data() + m * jpeg.comp_info[i].v_samp_factor * DCTSIZE;
        if (read(&jpeg, planes.data(), lines) != lines) return 1;
    }
    for (int i = 0; i < count; ++i) {
        const auto &c = jpeg.comp_info[i];
        for (JDIMENSION y = 0; y < c.downsampled_height; ++y)
            for (JDIMENSION x = 0; x < c.downsampled_width; ++x) {
                unsigned v = rows[i][y][x];
                std::putchar(v >> 8);
                std::putchar(v & 255);
            }
    }
    return std::ferror(stdout);
}

int main() {
    jpeg_decompress_struct jpeg{};
    jpeg_error_mgr err{};
    jpeg.err = jpeg_std_error(&err);
    jpeg_create_decompress(&jpeg);
    jpeg_stdio_src(&jpeg, stdin);
    jpeg_read_header(&jpeg, TRUE);
    jpeg.raw_data_out = TRUE;
    jpeg_start_decompress(&jpeg);
    int result = jpeg.data_precision == 12 ? read_planes(jpeg, jpeg12_read_raw_data)
                                           : read_planes(jpeg, jpeg_read_raw_data);
    jpeg_finish_decompress(&jpeg);
    jpeg_destroy_decompress(&jpeg);
    return result || err.num_warnings;
}
