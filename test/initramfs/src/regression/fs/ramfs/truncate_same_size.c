// SPDX-License-Identifier: MPL-2.0

#define _GNU_SOURCE

#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#include "../../common/test.h"

#define TEST_FILE "/tmp/truncate_same_size"

static int fd = -1;
static const struct timespec old_times[2] = {
	{ .tv_sec = 1, .tv_nsec = 0 },
	{ .tv_sec = 1, .tv_nsec = 0 },
};

FN_SETUP(prepare)
{
	fd = CHECK(open(TEST_FILE, O_CREAT | O_RDWR | O_TRUNC, 0644));
	CHECK_WITH(write(fd, "abc", 3), _ret == 3);
}
END_SETUP()

FN_TEST(ftruncate_same_size_updates_mtime)
{
	struct stat st;

	TEST_SUCC(futimens(fd, old_times));
	TEST_SUCC(ftruncate(fd, 3));
	TEST_RES(fstat(fd, &st), st.st_size == 3 && st.st_mtim.tv_sec != 1);
}
END_TEST()

FN_TEST(truncate_same_size_updates_mtime)
{
	struct stat st;

	TEST_SUCC(futimens(fd, old_times));
	TEST_SUCC(truncate(TEST_FILE, 3));
	TEST_RES(fstat(fd, &st), st.st_size == 3 && st.st_mtim.tv_sec != 1);
}
END_TEST()

FN_TEST(o_trunc_empty_file_updates_mtime)
{
	struct stat st;
	int trunc_fd;

	TEST_SUCC(ftruncate(fd, 0));
	TEST_SUCC(futimens(fd, old_times));
	trunc_fd = TEST_SUCC(open(TEST_FILE, O_WRONLY | O_TRUNC));
	TEST_SUCC(close(trunc_fd));
	TEST_RES(fstat(fd, &st), st.st_size == 0 && st.st_mtim.tv_sec != 1);
}
END_TEST()

FN_SETUP(cleanup)
{
	CHECK(close(fd));
	CHECK(unlink(TEST_FILE));
}
END_SETUP()
