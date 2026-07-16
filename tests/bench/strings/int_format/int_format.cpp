// StringBuilder benchmark #2 — C++ reference (std::string + std::to_string).
// Shared logic with int_format.axle / int_format.rs — see the .axle file.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o int_format_cpp_o3 int_format.cpp

#include <cstdint>
#include <iostream>
#include <string>

int main() {
    const int64_t n = 500000;
    std::string sb;

    int64_t seed = 12345;
    for (int64_t i = 0; i < n; ++i) {
        seed = (seed * 48271) % 2147483647;
        sb += std::to_string(seed % 100000);
        sb += ",";
    }

    std::cout << static_cast<int64_t>(sb.size()) << "\n";
    return 0;
}
