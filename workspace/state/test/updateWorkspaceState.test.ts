import { setImmediate } from 'timers/promises'
import { prepareEmpty } from '@pnpm/prepare'
import { loadWorkspaceState, updateWorkspaceState, type UpdateWorkspaceStateOptions } from '../src/index.js'

/* eslint-disable no-await-in-loop */
test('the workspace state can be read while it is being updated', async () => {
  prepareEmpty()
  const opts = {
    allProjects: [],
    filteredInstall: false,
    pnpmfiles: [],
    settings: { autoInstallPeers: true },
    workspaceDir: process.cwd(),
  } as unknown as UpdateWorkspaceStateOptions
  await updateWorkspaceState(opts)

  for (let i = 0; i < 100; i++) {
    const update = updateWorkspaceState(opts)
    for (let j = 0; j < 20; j++) {
      expect(loadWorkspaceState(opts.workspaceDir)).toMatchObject({ settings: { autoInstallPeers: true } })
      await setImmediate()
    }
    await update
  }
})
/* eslint-enable no-await-in-loop */
