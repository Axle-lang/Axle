// StringBuilder benchmark #1 — C++ reference (std::string::append).
// Shared logic with append.axle / append.rs — see the .axle file.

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

    int64_t len = static_cast<int64_t>(sb.size());
    std::cout << len << "\n";
    std::cout << static_cast<int>(static_cast<unsigned char>(sb[0])) << "\n";
    std::cout << static_cast<int>(static_cast<unsigned char>(sb[len / 2])) << "\n";
    std::cout << static_cast<int>(static_cast<unsigned char>(sb[len - 1])) << "\n";
    return 0;
}
