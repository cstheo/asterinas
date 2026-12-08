// SPDX-License-Identifier: MPL-2.0

#define _GNU_SOURCE

#include <fcntl.h>
#include <linux/falloc.h>
#include <sys/stat.h>
#include <unistd.h>

#include "../../common/test.h"

#define TEST_FILE "/tmp/fallocate_times"

static int fd = -1;
static const struct timespec old_times[2] = {
	{ .tv_sec = 1, .tv_nsec = 0 },
	{ .tv_sec = 1, .tv_nsec = 0 },
};

FN_SETUP(prepare)
{
	fd = CHECK(open(TEST_FILE, O_CREAT | O_RDWR | O_TRUNC, 0644));
	CHECK(ftruncate(fd, 8192));
}
END_SETUP()

FN_TEST(keep_size_updates_mtime)
{
	struct stat st;

	TEST_SUCC(futimens(fd, old_times));
	TEST_SUCC(fallocate(fd, FALLOC_FL_KEEP_SIZE, 8192, 4096));
	TEST_RES(fstat(fd, &st), st.st_size == 8192 && st.st_mtim.tv_sec != 1);
}
END_TEST()

FN_TEST(punch_hole_updates_mtime)
{
	struct stat st;

	TEST_SUCC(futimens(fd, old_times));
	TEST_SUCC(fallocate(fd, FALLOC_FL_PUNCH_HOLE | FALLOC_FL_KEEP_SIZE, 0,
			    4096));
	TEST_RES(fstat(fd, &st), st.st_size == 8192 && st.st_mtim.tv_sec != 1);
}
END_TEST()

FN_SETUP(cleanup)
{
	CHECK(close(fd));
	CHECK(unlink(TEST_FILE));
}
END_SETUP()
