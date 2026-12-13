import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    // Run tests sequentially to avoid memory pressure from large string tests
    fileParallelism: false,
    coverage: {
      provider: 'v8',
      reporter: ['text', 'lcov', 'html'],
      reportsDirectory: './coverage',
      include: ['index.js'],
      exclude: ['node_modules', 'dist', '*.config.*', '__test__'],
    },
  },
});
