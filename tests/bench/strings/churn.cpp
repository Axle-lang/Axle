// StringBuilder benchmark #3 — C++ reference (append + materialise + clear).
// Shared logic with churn.axle / churn.rs — see the .axle file.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o churn_cpp_o3 churn.cpp

#include <cstdint>
#include <iostream>
#include <string>

int main() {
    const int64_t outer = 200000;
    const int64_t inner = 20;
    const std::string chunk = "xyz";

    std::string sb;
    int64_t acc = 0;
    for (int64_t o = 0; o < outer; ++o) {
        for (int64_t k = 0; k < inner; ++k) {
            sb.append(chunk);
        }
        std::string s = sb; // materialise (alloc + copy)
        acc += static_cast<int64_t>(static_cast<unsigned char>(s[0]));
        sb.clear();
    }

    std::cout << acc << "\n";
    return 0;
}
