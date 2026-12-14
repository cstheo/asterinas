// SPDX-License-Identifier: MPL-2.0

#define _GNU_SOURCE

#include <dirent.h>
#include <sys/vfs.h>

#include "fuse_server.h"

#define DIR_PATH MOUNT_DIR "/dir"
#define FUSE_SUPER_MAGIC 0x65735546

static int has_entry(const char *dir_path, const char *name)
{
	DIR *dir = CHECK_WITH(opendir(dir_path), _ret != NULL);
	struct dirent *entry;
	int found = 0;

	while ((entry = readdir(dir)) != NULL)
		if (strcmp(entry->d_name, name) == 0)
			found = 1;
	CHECK(closedir(dir));

	return found;
}

FN_SETUP(start_fuse)
{
	start_fuse();
}
END_SETUP()

FN_TEST(mkdir)
{
	struct stat stat_buf;

	TEST_SUCC(mkdir(DIR_PATH, 0750));
	TEST_RES(stat(DIR_PATH, &stat_buf),
		 stat_buf.st_mode == (S_IFDIR | 0750));
	TEST_ERRNO(mkdir(DIR_PATH, 0750), EEXIST);
}
END_TEST()

FN_TEST(readdir)
{
	TEST_SUCC(mknod(DIR_PATH "/a", S_IFREG | 0644, 0));
	TEST_SUCC(mknod(DIR_PATH "/b", S_IFREG | 0644, 0));

	TEST_RES(has_entry(MOUNT_DIR, "dir"), _ret == 1);
	TEST_RES(has_entry(DIR_PATH, "a"), _ret == 1);
	TEST_RES(has_entry(DIR_PATH, "b"), _ret == 1);
	TEST_RES(has_entry(DIR_PATH, "dir"), _ret == 0);
}
END_TEST()

FN_TEST(rename)
{
	struct stat stat_buf;

	TEST_SUCC(rename(DIR_PATH "/a", MOUNT_DIR "/c"));
	TEST_ERRNO(stat(DIR_PATH "/a", &stat_buf), ENOENT);
	TEST_SUCC(stat(MOUNT_DIR "/c", &stat_buf));

	TEST_SUCC(rename(MOUNT_DIR "/c", DIR_PATH "/b"));
	TEST_ERRNO(stat(MOUNT_DIR "/c", &stat_buf), ENOENT);
	TEST_RES(has_entry(DIR_PATH, "b"), _ret == 1);
}
END_TEST()

FN_TEST(symlink)
{
	char target[16];
	struct stat stat_buf;

	TEST_SUCC(symlink("dir/b", MOUNT_DIR "/link"));
	TEST_RES(readlink(MOUNT_DIR "/link", target, sizeof(target)),
		 _ret == 5 && memcmp(target, "dir/b", 5) == 0);
	TEST_RES(lstat(MOUNT_DIR "/link", &stat_buf),
		 S_ISLNK(stat_buf.st_mode));
	TEST_RES(stat(MOUNT_DIR "/link", &stat_buf), S_ISREG(stat_buf.st_mode));
	TEST_SUCC(unlink(MOUNT_DIR "/link"));
}
END_TEST()

FN_TEST(rmdir)
{
	struct stat stat_buf;

	TEST_ERRNO(rmdir(DIR_PATH), ENOTEMPTY);
	TEST_ERRNO(unlink(DIR_PATH "/a"), ENOENT);
	TEST_SUCC(unlink(DIR_PATH "/b"));
	TEST_SUCC(rmdir(DIR_PATH));
	TEST_ERRNO(stat(DIR_PATH, &stat_buf), ENOENT);
}
END_TEST()

FN_TEST(statfs)
{
	struct statfs statfs_buf;

	TEST_RES(statfs(MOUNT_DIR, &statfs_buf),
		 statfs_buf.f_type == FUSE_SUPER_MAGIC);
}
END_TEST()

FN_TEST(stop_fuse)
{
	TEST_SUCC(stop_fuse());
}
END_TEST()
