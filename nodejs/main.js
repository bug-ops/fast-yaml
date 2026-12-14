try {
  module.exports = require('./index.js');
} catch (error) {
  // Matches the binaries listed in package.json `files`.
  const supported = [
    'darwin-arm64',
    'darwin-x64',
    'linux-arm64-gnu',
    'linux-x64-gnu',
    'linux-x64-musl',
    'win32-arm64-msvc',
    'win32-x64-msvc',
  ];
  let triple = `${process.platform}-${process.arch}`;
  if (process.platform === 'linux') {
    const header = process.report?.getReport?.().header;
    triple += header?.glibcVersionRuntime ? '-gnu' : '-musl';
  } else if (process.platform === 'win32') {
    triple += '-msvc';
  }
  if (supported.includes(triple)) {
    throw error;
  }
  throw new Error(
    `fastyaml-rs: no prebuilt binary for ${triple}; supported: ${supported.join(', ')}`,
    { cause: error }
  );
}
