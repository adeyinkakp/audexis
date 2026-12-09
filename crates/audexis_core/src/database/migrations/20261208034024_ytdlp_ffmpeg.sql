CREATE TABLE media_tool_installations (
    tool TEXT PRIMARY KEY NOT NULL CHECK (tool IN ('yt-dlp', 'ffmpeg')),
    executable_path TEXT NOT NULL
);
