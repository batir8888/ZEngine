# Benchmark project generator (see scripts/bench.cmd).
add_executable(prism_bench_gen bench_gen.cpp)
target_link_libraries(prism_bench_gen PRIVATE prism_core)
