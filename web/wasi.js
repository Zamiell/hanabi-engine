// A minimal WASI (preview 1) host for running the engine's command-line build
// in a browser worker or in Node. It supplies only what the engine uses:
// arguments, standard input from a string, standard output and error, clocks
// and random bytes. There is no file system; the replay is read from stdin.

const SUCCESS = 0;
const BAD_FILE = 8;
const NOT_SUPPORTED = 52;

class Exit extends Error {
  constructor(code) {
    super(`exit ${code}`);
    this.code = code;
  }
}

/**
 * Runs a compiled WASI command once.
 *
 * @param {WebAssembly.Module} module The compiled engine.
 * @param {string[]} args Arguments, including the program name.
 * @param {string} stdin Text supplied on standard input.
 * @param {(fd: number, text: string) => void} onOutput Called with each write
 *   to standard output (1) or standard error (2).
 * @returns {Promise<number>} The exit code.
 */
export async function runWasi(module, args, stdin, onOutput) {
  const encoder = new TextEncoder();
  const decoders = { 1: new TextDecoder(), 2: new TextDecoder() };
  const encodedArgs = args.map((arg) => encoder.encode(`${arg}\0`));
  const input = encoder.encode(stdin);
  let inputOffset = 0;
  let memory;

  const view = () => new DataView(memory.buffer);
  const bytes = () => new Uint8Array(memory.buffer);
  // Each I/O vector is a (pointer, length) pair of 32-bit values.
  function* iovecs(pointer, count) {
    for (let index = 0; index < count; index++) {
      yield [
        view().getUint32(pointer + index * 8, true),
        view().getUint32(pointer + index * 8 + 4, true),
      ];
    }
  }

  const wasi = {
    args_sizes_get(countPointer, sizePointer) {
      view().setUint32(countPointer, encodedArgs.length, true);
      const size = encodedArgs.reduce((total, arg) => total + arg.length, 0);
      view().setUint32(sizePointer, size, true);
      return SUCCESS;
    },
    args_get(argvPointer, bufferPointer) {
      let offset = bufferPointer;
      encodedArgs.forEach((arg, index) => {
        view().setUint32(argvPointer + index * 4, offset, true);
        bytes().set(arg, offset);
        offset += arg.length;
      });
      return SUCCESS;
    },
    environ_sizes_get(countPointer, sizePointer) {
      view().setUint32(countPointer, 0, true);
      view().setUint32(sizePointer, 0, true);
      return SUCCESS;
    },
    environ_get() {
      return SUCCESS;
    },
    fd_write(fd, iovs, iovsLength, writtenPointer) {
      if (fd !== 1 && fd !== 2) {
        return BAD_FILE;
      }
      let written = 0;
      for (const [pointer, length] of iovecs(iovs, iovsLength)) {
        const chunk = bytes().slice(pointer, pointer + length);
        onOutput(fd, decoders[fd].decode(chunk, { stream: true }));
        written += length;
      }
      view().setUint32(writtenPointer, written, true);
      return SUCCESS;
    },
    fd_read(fd, iovs, iovsLength, readPointer) {
      if (fd !== 0) {
        return BAD_FILE;
      }
      let read = 0;
      for (const [pointer, length] of iovecs(iovs, iovsLength)) {
        const chunk = input.subarray(inputOffset, inputOffset + length);
        bytes().set(chunk, pointer);
        inputOffset += chunk.length;
        read += chunk.length;
        if (chunk.length < length) {
          break;
        }
      }
      view().setUint32(readPointer, read, true);
      return SUCCESS;
    },
    fd_fdstat_get(fd, pointer) {
      if (fd > 2) {
        return BAD_FILE;
      }
      // A character device with no flags or rights restrictions.
      bytes().fill(0, pointer, pointer + 24);
      view().setUint8(pointer, 2);
      view().setBigUint64(pointer + 8, 0xffffffffffffffffn, true);
      view().setBigUint64(pointer + 16, 0xffffffffffffffffn, true);
      return SUCCESS;
    },
    fd_close() {
      return SUCCESS;
    },
    // No preopened directories: there is no file system.
    fd_prestat_get() {
      return BAD_FILE;
    },
    fd_prestat_dir_name() {
      return BAD_FILE;
    },
    clock_res_get(_id, pointer) {
      view().setBigUint64(pointer, 1000n, true);
      return SUCCESS;
    },
    clock_time_get(id, _precision, pointer) {
      const nanoseconds =
        id === 0
          ? BigInt(Date.now()) * 1_000_000n
          : BigInt(Math.round(performance.now() * 1_000_000));
      view().setBigUint64(pointer, nanoseconds, true);
      return SUCCESS;
    },
    random_get(pointer, length) {
      for (let offset = 0; offset < length; offset += 65_536) {
        const size = Math.min(65_536, length - offset);
        crypto.getRandomValues(
          new Uint8Array(memory.buffer, pointer + offset, size),
        );
      }
      return SUCCESS;
    },
    sched_yield() {
      return SUCCESS;
    },
    proc_exit(code) {
      throw new Exit(code);
    },
  };

  const imports = {
    wasi_snapshot_preview1: new Proxy(wasi, {
      get: (target, name) => target[name] ?? (() => NOT_SUPPORTED),
    }),
  };
  const instance = await WebAssembly.instantiate(module, imports);
  memory = instance.exports.memory;
  try {
    instance.exports._start();
    return 0;
  } catch (error) {
    if (error instanceof Exit) {
      return error.code;
    }
    throw error;
  }
}
