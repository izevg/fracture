type VersionSpec = {
  blocks: readonly number[];
  correctionBytes: number;
  alignment: readonly number[];
};

// ISO/IEC 18004 Model 2, level M. Blocks list their data codeword counts in order.
const VERSIONS: readonly VersionSpec[] = [
  { blocks: [16], correctionBytes: 10, alignment: [] },
  { blocks: [28], correctionBytes: 16, alignment: [6, 18] },
  { blocks: [44], correctionBytes: 26, alignment: [6, 22] },
  { blocks: [32, 32], correctionBytes: 18, alignment: [6, 26] },
  { blocks: [43, 43], correctionBytes: 24, alignment: [6, 30] },
  { blocks: [27, 27, 27, 27], correctionBytes: 16, alignment: [6, 34] },
  { blocks: [31, 31, 31, 31], correctionBytes: 18, alignment: [6, 22, 38] },
  { blocks: [38, 38, 39, 39], correctionBytes: 22, alignment: [6, 24, 42] },
  { blocks: [36, 36, 36, 37, 37], correctionBytes: 22, alignment: [6, 26, 46] },
  { blocks: [43, 43, 43, 43, 44], correctionBytes: 26, alignment: [6, 28, 50] },
];

const QUIET_ZONE = 4;

function appendBits(bits: number[], value: number, width: number) {
  for (let shift = width - 1; shift >= 0; shift--) {
    bits.push((value >>> shift) & 1);
  }
}

function dataCodewords(bytes: Uint8Array, utf8: boolean, countBits: number, capacity: number) {
  const bits: number[] = [];
  if (utf8) {
    appendBits(bits, 0b0111, 4); // ECI mode
    appendBits(bits, 26, 8); // UTF-8 assignment number
  }
  appendBits(bits, 0b0100, 4); // Byte mode
  appendBits(bits, bytes.length, countBits);
  for (const byte of bytes) appendBits(bits, byte, 8);
  appendBits(bits, 0, Math.min(4, capacity * 8 - bits.length));
  appendBits(bits, 0, (8 - bits.length % 8) % 8);

  const data: number[] = [];
  for (let offset = 0; offset < bits.length; offset += 8) {
    data.push(bits.slice(offset, offset + 8).reduce((byte, bit) => (byte << 1) | bit, 0));
  }
  for (let pad = 0; data.length < capacity; pad++) data.push(pad % 2 ? 0x11 : 0xec);
  return data;
}

function fieldMultiply(left: number, right: number) {
  let product = 0;
  while (right !== 0) {
    if (right & 1) product ^= left;
    right >>>= 1;
    left <<= 1;
    if (left & 0x100) left ^= 0x11d;
  }
  return product;
}

function correctionGenerator(degree: number) {
  let polynomial = [1];
  for (let power = 0, root = 1; power < degree; power++, root = fieldMultiply(root, 2)) {
    const next = [...polynomial, 0];
    polynomial.forEach((coefficient, index) => {
      next[index + 1] ^= fieldMultiply(coefficient, root);
    });
    polynomial = next;
  }
  return polynomial;
}

function correctionCodewords(block: number[], generator: number[]) {
  const remainder = [...block, ...Array<number>(generator.length - 1).fill(0)];
  for (let offset = 0; offset < block.length; offset++) {
    const factor = remainder[offset];
    generator.forEach((coefficient, index) => {
      remainder[offset + index] ^= fieldMultiply(coefficient, factor);
    });
  }
  return remainder.slice(block.length);
}

function interleave(data: number[], { blocks, correctionBytes }: VersionSpec) {
  let offset = 0;
  const dataBlocks = blocks.map((length) => {
    const block = data.slice(offset, offset + length);
    offset += length;
    return block;
  });
  const generator = correctionGenerator(correctionBytes);
  const correctionBlocks = dataBlocks.map((block) => correctionCodewords(block, generator));
  const result: number[] = [];
  for (const group of [dataBlocks, correctionBlocks]) {
    const width = Math.max(...group.map((block) => block.length));
    for (let column = 0; column < width; column++) {
      for (const block of group) {
        if (column < block.length) result.push(block[column]);
      }
    }
  }
  return result;
}

function bchCode(value: number, remainderBits: number, polynomial: number) {
  let remainder = value << remainderBits;
  for (let bit = 31 - Math.clz32(remainder); bit >= remainderBits; bit--) {
    if ((remainder >>> bit) & 1) remainder ^= polynomial << (bit - remainderBits);
  }
  return (value << remainderBits) | remainder;
}

type SetModule = (x: number, y: number, dark: boolean) => void;

function drawFormat(set: SetModule, size: number, mask: number) {
  // The two error correction bits are 00 for level M.
  const format = bchCode(mask, 10, 0x537) ^ 0x5412;
  const bit = (index: number) => Boolean((format >>> index) & 1);

  for (let i = 0; i <= 5; i++) set(8, i, bit(i));
  set(8, 7, bit(6));
  set(8, 8, bit(7));
  set(7, 8, bit(8));
  for (let i = 9; i < 15; i++) set(14 - i, 8, bit(i));
  for (let i = 0; i < 8; i++) set(size - 1 - i, 8, bit(i));
  for (let i = 8; i < 15; i++) set(8, size - 15 + i, bit(i));
  set(8, size - 8, true);
}

function square(size: number) {
  return Array.from({ length: size }, () => Array<boolean>(size).fill(false));
}

function functionModules(version: number, alignment: readonly number[]) {
  const size = version * 4 + 17;
  const modules = square(size);
  const reserved = square(size);
  const set: SetModule = (x, y, dark) => {
    if (x >= 0 && x < size && y >= 0 && y < size) {
      modules[y][x] = dark;
      reserved[y][x] = true;
    }
  };

  for (let i = 0; i < size; i++) {
    set(6, i, i % 2 === 0);
    set(i, 6, i % 2 === 0);
  }
  for (const [x, y] of [[3, 3], [size - 4, 3], [3, size - 4]]) {
    for (let dy = -4; dy <= 4; dy++) {
      for (let dx = -4; dx <= 4; dx++) {
        const layer = Math.max(Math.abs(dx), Math.abs(dy));
        set(x + dx, y + dy, layer !== 2 && layer !== 4);
      }
    }
  }
  for (const y of alignment) {
    for (const x of alignment) {
      if ((x === 6 && (y === 6 || y === size - 7)) || (y === 6 && x === size - 7)) continue;
      for (let dy = -2; dy <= 2; dy++) {
        for (let dx = -2; dx <= 2; dx++) {
          set(x + dx, y + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
        }
      }
    }
  }

  drawFormat(set, size, 0);
  if (version >= 7) {
    const code = bchCode(version, 12, 0x1f25);
    for (let i = 0; i < 18; i++) {
      const x = size - 11 + i % 3;
      const y = Math.floor(i / 3);
      const dark = Boolean((code >>> i) & 1);
      set(x, y, dark);
      set(y, x, dark);
    }
  }
  return { modules, reserved };
}

function placeCodewords(modules: boolean[][], reserved: boolean[][], codewords: number[]) {
  const size = modules.length;
  let offset = 0;
  let up = true;
  for (let right = size - 1; right > 0; right -= 2) {
    if (right === 6) right--;
    for (let row = 0; row < size; row++) {
      const y = up ? size - 1 - row : row;
      for (let x = right; x >= right - 1; x--) {
        if (reserved[y][x] || offset >= codewords.length * 8) continue;
        modules[y][x] = Boolean((codewords[offset >>> 3] >>> (7 - (offset & 7))) & 1);
        offset++;
      }
    }
    up = !up;
  }
}

const MASKS = [
  (x: number, y: number) => (x + y) % 2 === 0,
  (_x: number, y: number) => y % 2 === 0,
  (x: number) => x % 3 === 0,
  (x: number, y: number) => (x + y) % 3 === 0,
  (x: number, y: number) => (Math.floor(y / 2) + Math.floor(x / 3)) % 2 === 0,
  (x: number, y: number) => (x * y) % 2 + (x * y) % 3 === 0,
  (x: number, y: number) => ((x * y) % 2 + (x * y) % 3) % 2 === 0,
  (x: number, y: number) => ((x + y) % 2 + (x * y) % 3) % 2 === 0,
];

function linePenalty(line: boolean[]) {
  // Segment lengths make the finder-like 1:1:3:1:1 check work at any scale.
  const runs = [0];
  let previous = false;
  for (const dark of line) {
    if (dark !== previous) runs.push(0);
    runs[runs.length - 1]++;
    previous = dark;
  }
  let penalty = runs.reduce((total, length) => total + (length >= 5 ? length - 2 : 0), 0);
  // Treat the area just outside the symbol as light for finder detection.
  runs[0] += line.length;
  if (previous) runs.push(line.length);
  else runs[runs.length - 1] += line.length;

  for (let i = 1; i + 5 < runs.length; i += 2) {
    const width = runs[i];
    if (runs[i + 1] === width && runs[i + 2] === 3 * width && runs[i + 3] === width && runs[i + 4] === width) {
      const before = runs[i - 1];
      const after = runs[i + 5];
      if (before >= 4 * width && after >= width) penalty += 40;
      if (after >= 4 * width && before >= width) penalty += 40;
    }
  }
  return penalty;
}

function maskPenalty(matrix: boolean[][]) {
  let penalty = 0;
  let darkCount = 0;
  for (const [y, row] of matrix.entries()) {
    penalty += linePenalty(row) + linePenalty(matrix.map((other) => other[y]));
    for (const [x, dark] of row.entries()) {
      if (dark) darkCount++;
      const nextRow = matrix[y + 1];
      if (nextRow && row[x + 1] === dark && nextRow[x] === dark && nextRow[x + 1] === dark) {
        penalty += 3;
      }
    }
  }
  const moduleCount = matrix.length ** 2;
  return penalty + 10 * Math.floor(Math.abs(20 * darkCount / moduleCount - 10));
}

/** Encode text as a level M QR symbol, including the four-module light quiet zone. */
export function encodeQrMatrix(text: string): boolean[][] {
  const bytes = new TextEncoder().encode(text);
  const utf8 = bytes.some((byte) => byte >= 0x80);
  for (const [index, spec] of VERSIONS.entries()) {
    const version = index + 1;
    const countBits = version < 10 ? 8 : 16;
    const capacity = spec.blocks.reduce((total, length) => total + length, 0);
    const bitLength = 4 + countBits + bytes.length * 8 + (utf8 ? 12 : 0);
    if (bitLength > capacity * 8) continue;

    const codewords = interleave(dataCodewords(bytes, utf8, countBits, capacity), spec);
    const { modules, reserved } = functionModules(version, spec.alignment);
    placeCodewords(modules, reserved, codewords);

    let best = modules;
    let lowest = Infinity;
    for (const [index, mask] of MASKS.entries()) {
      const candidate = modules.map((row, y) => row.map((dark, x) => dark !== (!reserved[y][x] && mask(x, y))));
      drawFormat((x, y, dark) => { candidate[y][x] = dark; }, modules.length, index);
      const penalty = maskPenalty(candidate);
      if (penalty < lowest) {
        best = candidate;
        lowest = penalty;
      }
    }

    const withQuietZone = square(modules.length + QUIET_ZONE * 2);
    best.forEach((row, y) => {
      row.forEach((dark, x) => { withQuietZone[y + QUIET_ZONE][x + QUIET_ZONE] = dark; });
    });
    return withQuietZone;
  }
  throw new RangeError("Text exceeds the capacity of a version 10 QR code at level M");
}
