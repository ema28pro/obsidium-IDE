// Une dos extensiones con el servidor: `commit-message`, que escribe el mensaje con IA (commit_message.rs), y la de Git, que
// le pide ramas, commits y archivos (git.rs).

import { CommandsRegistry } from 'vs/platform/commands/common/commands.js';
import { IRemoteAgentService } from 'vs/workbench/services/remote/common/remoteAgentService.js';

for (const [command, channel] of [['_obsidium.commitMessage', 'obsidiumCommitMessage'], ['_obsidium.git', 'obsidiumGit']]) {
	CommandsRegistry.registerCommand(command, (accessor, method: string, arg: unknown) => {
		const connection = accessor.get(IRemoteAgentService).getConnection();
		if (!connection) {
			throw new Error('Sin conexion con el servidor');
		}
		return connection.getChannel(channel).call(method, [arg]);
	});
}
