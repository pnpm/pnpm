import path from 'path'

export interface IParseResult {
  buffer: ArrayBufferLike
  files: Map<string, IFile>
}

export interface IFile {
  offset: number
  mode: number
  size: number
}

const ZERO: number = '0'.charCodeAt(0)
const FILE_TYPE_HARD_LINK: number = '1'.charCodeAt(0)
const FILE_TYPE_SYMLINK: number = '2'.charCodeAt(0)
const FILE_TYPE_DIRECTORY: number = '5'.charCodeAt(0)
const SPACE: number = ' '.charCodeAt(0)
const NEWLINE: number = '\n'.charCodeAt(0)
const SLASH: number = '/'.charCodeAt(0)
const BACKSLASH: number = '\\'.charCodeAt(0)
const FILE_TYPE_PAX_HEADER: number = 'x'.charCodeAt(0)
const FILE_TYPE_PAX_GLOBAL_HEADER: number = 'g'.charCodeAt(0)
const FILE_TYPE_LONGLINK: number = 'L'.charCodeAt(0)

const MODE_OFFSET = 100
const FILE_SIZE_OFFSET = 124
const CHECKSUM_OFFSET = 148
const FILE_TYPE_OFFSET = 156
const PREFIX_OFFSET = 345

// See TAR specification here: https://www.gnu.org/software/tar/manual/html_node/Standard.html
export function parseTarball (buffer: Buffer): IParseResult {
  const files = new Map<string, IFile>()

  let pathTrimmed: boolean = false

  let mode: number = 0
  let fileSize: number = 0
  let fileType: number = 0

  let prefix: string = ''
  let fileName: string = ''
  let longLinkPath = ''

  // If a PAX extended header record is encountered and has a path field, it overrides the next entry's path.
  let paxHeaderPath: string = ''
  let paxHeaderFileSize: number | undefined

  let blockBytes: number = 0

  let blockStart: number = 0
  while (buffer[blockStart] !== 0) {
    // A complete 512-byte header must be available. Otherwise the archive is
    // truncated and continuing would read fields from past the buffer.
    if (blockStart + 512 > buffer.length) {
      throw new Error(`Unexpected end of TAR archive at offset ${blockStart}: expected a 512-byte header`)
    }

    // Parse out a TAR header. header size is 512 bytes.
    // The file type is a single byte at offset 156 in the header
    fileType = buffer[blockStart + FILE_TYPE_OFFSET]
    if (paxHeaderFileSize !== undefined) {
      fileSize = paxHeaderFileSize
      paxHeaderFileSize = undefined
    } else {
      // The file size is an octal number encoded as UTF-8. It is terminated by a NUL or space. Maximum length 12 characters.
      fileSize = parseOctal(blockStart + FILE_SIZE_OFFSET, 12)
    }

    const expectedCheckSum: number = parseOctal(blockStart + CHECKSUM_OFFSET, 8)
    const actualCheckSum: number = checkSum(blockStart)
    if (expectedCheckSum !== actualCheckSum) {
      throw new Error(
        `Invalid checksum for TAR header at offset ${blockStart}. Expected ${expectedCheckSum}, got ${actualCheckSum}`
      )
    }

    // Mark that the first path segment has not been removed.
    pathTrimmed = false

    let pathEndsWithSlash: boolean
    if (longLinkPath) {
      fileName = removeFirstSegment(longLinkPath)
      pathEndsWithSlash = longLinkPath.endsWith('/')
      longLinkPath = ''
    } else if (paxHeaderPath) {
      fileName = removeFirstSegment(paxHeaderPath)
      pathEndsWithSlash = paxHeaderPath.endsWith('/')

      // The PAX header only applies to the immediate next entry.
      paxHeaderPath = ''
    } else {
      pathEndsWithSlash = nameFieldEndsWithSlash(blockStart)

      // The full file path is an optional prefix at offset 345, followed by the file name at offset 0, separated by a '/'.
      // Both values are terminated by a NUL if not using the full length of the field.
      prefix = parseString(blockStart + PREFIX_OFFSET, 155)

      // If the prefix is present and did not contain a `/` or `\\`, then the prefix is the first path segment and should be dropped entirely.
      if (prefix && !pathTrimmed) {
        pathTrimmed = true
        prefix = ''
      }

      // Get the base filename at offset 0, up to 100 characters (where the mode field begins).
      fileName = parseString(blockStart, MODE_OFFSET)

      if (prefix) {
        // If the prefix was not trimmed entirely (or absent), need to join with the remaining filename
        fileName = `${prefix}/${fileName}`
      }
    }

    if (fileName.includes('./') || fileName.includes('.\\')) {
      // Normalize path traversal attempts (including Windows backslash traversal)
      // Replaces backslashes with forward slashes and uses POSIX path normalization to resolve ..
      fileName = path.posix.join('/', fileName.replaceAll('\\', '/')).slice(1)
    }

    // node-tar, which npm uses, reads a regular file whose path ends in `/` as a directory,
    // and reads a directory as having no content, whatever its size field says.
    if ((fileType === 0 || fileType === ZERO) && pathEndsWithSlash) {
      fileType = FILE_TYPE_DIRECTORY
    }
    if (fileType === FILE_TYPE_DIRECTORY) {
      fileSize = 0
    }

    // `fileSize` may come from a PAX `size=` record (handled below), whose
    // decimal value can exceed a safe integer; a header's octal field cannot.
    // The block arithmetic needs a non-negative safe integer from either.
    if (!Number.isSafeInteger(fileSize) || fileSize < 0) {
      throw new Error(`Invalid file size for TAR header at offset ${blockStart}`)
    }

    // The total size is an integer number of 512 byte blocks, plus one block
    // for the header. Floating-point arithmetic, rather than 32-bit bitwise
    // operators, keeps the stride correct for a size at or above 2^31, which
    // would otherwise truncate to zero and loop on one record forever. Forward
    // progress, and so loop termination, rests on this and the
    // header-availability check above, not on the safe-integer guard.
    blockBytes = 512 + Math.ceil(fileSize / 512) * 512

    // Values '\0' and '0' are normal files.
    // Treat all other file types as non-existent
    // However, we still need to parse the name to handle collisions
    switch (fileType) {
    case 0:
    case ZERO:
    case FILE_TYPE_HARD_LINK:
      // The file mode is an octal number encoded as UTF-8. It is terminated by a NUL or space. Maximum length 8 characters.
      mode = parseOctal(blockStart + MODE_OFFSET, 8)

      // The TAR format is an append-only data structure; as such later entries with the same name supercede earlier ones.
      files.set(fileName.replaceAll('//', '/'), { offset: blockStart + 512, mode, size: fileSize })
      break
    case FILE_TYPE_DIRECTORY:
    case FILE_TYPE_SYMLINK:
      // Skip
      break
    case FILE_TYPE_PAX_HEADER:
      parsePaxHeader(blockStart + 512, fileSize, false)
      break
    case FILE_TYPE_PAX_GLOBAL_HEADER:
      parsePaxHeader(blockStart + 512, fileSize, true)
      break
    case FILE_TYPE_LONGLINK: {
      // Read the long filename
      longLinkPath = buffer.toString('utf8', blockStart + 512, blockStart + 512 + fileSize).replace(/\0.*/, '')
      break
    }
    default:
      throw new Error(`Unsupported file type ${fileType} for file ${fileName}.`)
    }

    // Move to the next record in the TAR archive.
    blockStart += blockBytes
  }

  return { files, buffer: buffer.buffer }

  /**
   * Computes the checksum for the TAR header at the specified `offset`.
   * @param offset - The current offset into the tar buffer
   * @returns The header checksum
   */
  function checkSum (offset: number): number {
    let sum: number = 256
    let i: number = offset

    const checksumStart: number = offset + 148
    const checksumEnd: number = offset + 156
    const blockEnd: number = offset + 512

    for (; i < checksumStart; i++) {
      sum += buffer[i]
    }

    for (i = checksumEnd; i < blockEnd; i++) {
      sum += buffer[i]
    }

    return sum
  }

  /**
   * node-tar checks only the name field, not the ustar prefix, for a trailing `/`.
   */
  function nameFieldEndsWithSlash (offset: number): boolean {
    let nameEnd: number = offset
    while (nameEnd < offset + MODE_OFFSET && buffer[nameEnd] !== 0) {
      nameEnd++
    }
    return nameEnd > offset && buffer[nameEnd - 1] === SLASH
  }

  /**
   * Parses a PAX header, which is a series of key/value pairs.
   *
   * @param offset - Offset into the buffer where the PAX header starts
   * @param length - Length of the PAX header, in bytes
   * @param global - Whether this is a global PAX header
   * @returns The path field, if present
   */
  function parsePaxHeader (offset: number, length: number, global: boolean): void {
    const end: number = offset + length
    // The declared length is attacker-controlled and must stay within the
    // archive. Otherwise the scan below walks up to `length` bytes past the
    // buffer looking for a space — work an attacker can inflate to gigabytes
    // with a tiny archive. This mirrors the header-availability check in the
    // main loop.
    if (end > buffer.length) {
      throw new Error(`Unexpected end of TAR archive: PAX header at offset ${offset} declares a payload past the archive`)
    }
    let i: number = offset
    while (i < end) {
      const lineStart: number = i
      while (i < end && buffer[i] !== SPACE) {
        i++
      }

      // The format of a PAX header line is "%d %s=%s\n". The length digits
      // are terminated by a space; without one the record is malformed.
      if (i >= end) {
        throw new Error('Invalid PAX record format: missing space delimiter')
      }

      const strLen: string = buffer.toString('utf-8', lineStart, i)
      const len: number = parseInt(strLen, 10)
      // The length is attacker-controlled. Reject a value that is not a
      // positive integer, runs past the PAX payload, or does not move the
      // cursor past the length digits. A negative or too-small length moved
      // the cursor backward or kept it still, so the same record parsed
      // forever.
      if (isNaN(len) || len <= 0 || lineStart + len > end || lineStart + len <= i) {
        throw new Error(`Invalid length in PAX record: ${strLen}`)
      }

      // Skip the space.
      i++

      const lineEnd: number = lineStart + len

      // A well-formed record ends with the "\n" terminator at lineEnd - 1.
      if (buffer[lineEnd - 1] !== NEWLINE) {
        throw new Error('Invalid PAX record format: missing newline terminator')
      }

      const record: string = buffer.toString('utf-8', i, lineEnd - 1)
      i = lineEnd

      const equalSign: number = record.indexOf('=')
      const keyword: string = record.slice(0, equalSign)

      if (keyword === 'path') {
        if (global) {
          throw new Error(`Unexpected global PAX path: ${record}`)
        }
        paxHeaderPath = record.slice(equalSign + 1)
      } else if (keyword === 'size') {
        const size: number = parseInt(record.slice(equalSign + 1), 10)
        if (isNaN(size) || size < 0) {
          throw new Error(`Invalid size in PAX record: ${record}`)
        }
        if (global) {
          throw new Error(`Unexpected global PAX file size: ${record}`)
        }
        paxHeaderFileSize = size
      } else {
        // Ignore. Not relevant.
        continue
      }
    }
  }

  /**
   * Parses a UTF-8 string at the specified `offset`, up to `length` characters. If it ends early, it will be terminated by a NUL.
   * Will trim the first segment if `pathTrimmed` is currently false and the string contains a `/` or `\\`.
   */
  function parseString (offset: number, length: number): string {
    let end: number = offset
    const max: number = length + offset
    for (let char: number = buffer[end]; char !== 0 && end !== max; char = buffer[++end]) {
      if (!pathTrimmed && (char === SLASH || char === BACKSLASH)) {
        pathTrimmed = true
        offset = end + 1
      }
    }
    return buffer.toString('utf8', offset, end)
  }

  /**
   * Parses an octal number at the specified `offset`, up to `length` characters. If it ends early, it will be terminated by either
   * a NUL or a space.
   */
  function parseOctal (offset: number, length: number) {
    const val = buffer.subarray(offset, offset + length)
    offset = 0

    // Older versions of tar can prefix with spaces
    while (offset < val.length && val[offset] === SPACE) offset++
    const end = clamp(indexOf(val, SPACE, offset, val.length), val.length, val.length)
    while (offset < end && val[offset] === 0) offset++
    if (end === offset) return 0
    return parseInt(val.slice(offset, end).toString(), 8)
  }
  // eslint-enable no-var
}

function indexOf (block: Buffer, num: number, offset: number, end: number): number {
  for (; offset < end; offset++) {
    if (block[offset] === num) return offset
  }
  return end
}

function clamp (index: number, len: number, defaultValue: number): number {
  if (typeof index !== 'number') return defaultValue
  index = ~~index // Coerce to integer.
  if (index >= len) return len
  if (index >= 0) return index
  index += len
  if (index >= 0) return index
  return 0
}

function removeFirstSegment (entryPath: string): string {
  const slashIndex = entryPath.indexOf('/')
  return slashIndex >= 0 ? entryPath.slice(slashIndex + 1) : entryPath
}
