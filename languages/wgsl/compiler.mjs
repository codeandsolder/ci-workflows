// Native transport: choose the caller's exact compiler for its source gate.
// A shader-only project without a Rust pin uses the pinned provider compiler.
// The shared Rust/WASI policy validates both the pin and release age.
import { fileURLToPath } from 'node:url';
import { loadCaller, chooseToolchain, requireAge } from '../../.github/actions/resolve-rust-toolchain/select.mjs';

export function wgslCompiler(callerRoot, providerRoot, module) {
  const caller = loadCaller(callerRoot, module) ?? loadCaller(providerRoot, module);
  return chooseToolchain({tier: 'routine', requested: '', caller}, module);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    if (process.argv.length !== 3) throw Error('usage: compiler.mjs CALLER_ROOT');
    const provider = fileURLToPath(new URL('../..', import.meta.url));
    const channel = wgslCompiler(process.argv[2], provider);
    await requireAge(channel);
    console.log(channel);
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
