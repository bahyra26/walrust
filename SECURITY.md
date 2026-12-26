# Security

Please report security problems privately: open the repository's **Security** tab and choose **Report a vulnerability**. Do not open a public issue, and leave out real phone numbers, session files and chat content.

Only the newest version gets fixes.

What is worth knowing when you look:

- Everything that arrives in a message is untrusted: text, names, file names, links and media.
- Received files are saved under a safe name and marked as coming from the internet. Types that could run something open their folder instead.
- The app lock keeps others from using the open window. Its password is stored only as a salted PBKDF2 hash, but it does not encrypt anything.
- Updates come only from this repository's releases, over HTTPS, and are installed only after a click and if their SHA-256 matches the one GitHub gives. They are not signed: whoever controls the repository controls the updates.
- Session and messages in `%LOCALAPPDATA%\Walrust` are not encrypted by Walrust. The Gemini API key is, with Windows' own encryption for the user's account.
