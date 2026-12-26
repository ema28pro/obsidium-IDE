// Une la extension `commit-message` con el servidor, que es quien lee los cambios y llama a la IA (commit_message.rs).

import { CommandsRegistry } from 'vs/platform/commands/common/commands.js';
import { IRemoteAgentService } from 'vs/workbench/services/remote/common/remoteAgentService.js';

CommandsRegistry.registerCommand('_obsidium.commitMessage', (accessor, method: string, arg: unknown) => {
	const connection = accessor.get(IRemoteAgentService).getConnection();
	if (!connection) {
		throw new Error('Sin conexion con el servidor');
	}
	return connection.getChannel('obsidiumCommitMessage').call(method, [arg]);
});
