// StringBuilder benchmark #1 — C++ reference (std::string::append).
// Shared logic with append.axle / append.rs — see the .axle file.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o append_cpp_o3 append.cpp

#include <cstdint>
#include <iostream>
#include <string>

int main() {
    const int64_t n = 1000000;
    const std::string chunk = "abcdefghijklmnop"; // 16 ASCII bytes

    std::string sb;
    for (int64_t i = 0; i < n; ++i) {
        sb.append(chunk);
    }

    std::cout << static_cast<int64_t>(sb.size()) << "\n";
    return 0;
}
