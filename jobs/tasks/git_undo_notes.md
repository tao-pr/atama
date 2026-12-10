undo the last commit, notes from team chat

- not pushed yet: git reset --soft HEAD~1, changes stay staged
- git reset HEAD~1 (mixed, the default) keeps the changes, but unstaged
- git reset --hard HEAD~1 throws the changes away!! careful
- only a typo in the message: git commit --amend
- already pushed: do NOT reset, the others have the commit. git revert <hash>
  makes a new commit that undoes it, then push
- to find the hash: git log --oneline
- lost a commit after reset --hard? git reflog shows it, then
  git reset --hard <hash> brings it back
