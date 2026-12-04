#include <stdint.h>
#include <sys/resource.h>

uint64_t plonk_peak_resident_bytes(void) {
    struct rusage usage;
    if (getrusage(RUSAGE_SELF, &usage) != 0 || usage.ru_maxrss <= 0) {
        return 0;
    }
    return (uint64_t)usage.ru_maxrss;
}
