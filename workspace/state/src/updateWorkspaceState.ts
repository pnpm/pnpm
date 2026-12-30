import fs from 'fs'
import path from 'path'
import util from 'util'
import { logger } from '@pnpm/logger'
import { type ConfigDependencies } from '@pnpm/types'
import { operation } from '@zkochan/retry'
import writeFileAtomic from 'write-file-atomic'
import { getFilePath } from './filePath.js'
import { createWorkspaceState } from './createWorkspaceState.js'
import { type WorkspaceStateSettings, type ProjectsList } from './types.js'

export interface UpdateWorkspaceStateOptions {
  allProjects: ProjectsList
  settings: WorkspaceStateSettings
  workspaceDir: string
  pnpmfiles: string[]
  filteredInstall: boolean
  configDependencies?: ConfigDependencies
}

export async function updateWorkspaceState (opts: UpdateWorkspaceStateOptions): Promise<void> {
  logger.debug({ msg: 'updating workspace state' })
  const workspaceState = createWorkspaceState(opts)
  const workspaceStateJSON = JSON.stringify(workspaceState, undefined, 2) + '\n'
  const cacheFile = getFilePath(opts.workspaceDir)
  await fs.promises.mkdir(path.dirname(cacheFile), { recursive: true })
  await writeFileAtomicWithRetry(cacheFile, workspaceStateJSON)
}

// On Windows, a file cannot be replaced while another process has it open.
async function writeFileAtomicWithRetry (filePath: string, content: string): Promise<void> {
  const op = operation({ factor: 2, maxTimeout: 100, minTimeout: 10, retries: 10 })
  return new Promise((resolve, reject) => {
    op.attempt(async () => {
      try {
        await writeFileAtomic(filePath, content)
        resolve()
      } catch (err: unknown) {
        if (!isFileLockError(err) || op.retry(err) === false) reject(err)
      }
    })
  })
}

function isFileLockError (err: unknown): err is NodeJS.ErrnoException {
  return util.types.isNativeError(err) && 'code' in err &&
    (err.code === 'EPERM' || err.code === 'EACCES' || err.code === 'EBUSY')
}
