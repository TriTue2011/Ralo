FROM tggw-builder:1.90
# A separate image leaves the shared M0-M4a builder untouched. Opus is linked
# statically from audiopus_sys; ffmpeg only decodes user-supplied audio containers.
RUN apt-get update && apt-get install -y --no-install-recommends cmake make pkg-config ffmpeg
