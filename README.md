# Workspace backup, 2026-12-10 (before VM restore to 30.11)

Encrypted archive of everything outside the code that dates after 30.11: Desktop/ai-ontology/PLAN.md and exemple-import.txt,
~/.claude/projects/<ai-ontology project>/ (chat transcripts, subagents, memory/), ~/.claude/settings.json, repo-local untracked files.

Restore (Git Bash):
    openssl enc -d -aes-256-cbc -pbkdf2 -in workspace-2026-12-10.tgz.enc -out workspace.tgz -pass pass:<PASSPHRASE>
    mkdir ws && tar -C ws -xzf workspace.tgz
    cp ws/Desktop-ai-ontology/* ~/Desktop/ai-ontology/
    cp -r ws/dot-claude/projects-ai-ontology/. ~/.claude/projects/c--Users-azeem-arshad-Desktop-ai-ontology-ai-ontology-com/
    cp ws/dot-claude/settings.json ~/.claude/settings.json
    cp -r ws/repo-local/. ~/Desktop/ai-ontology/ai-ontology.com/
The passphrase was shown in the chat that made this backup; it is not stored here.
