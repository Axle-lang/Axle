// StringBuilder benchmark #2 — C++ reference (std::string + std::to_string).
// Shared logic with int.axle / int.rs — see the .axle file.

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

    int64_t len = static_cast<int64_t>(sb.size());
    std::cout << len << "\n";
    std::cout << static_cast<int>(static_cast<unsigned char>(sb[0])) << "\n";
    std::cout << static_cast<int>(static_cast<unsigned char>(sb[len - 1])) << "\n";
    return 0;
}
