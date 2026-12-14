// SPDX-License-Identifier: MPL-2.0

#define _GNU_SOURCE

#include "fuse_server.h"

#define FILE_PATH MOUNT_DIR "/file"
#define DIRECT_PATH MOUNT_DIR "/direct"
#define DATA_SIZE (3 * 4096 + 123)

static char data[DATA_SIZE];
static char buf[DATA_SIZE + 1];

FN_SETUP(start_fuse)
{
	start_fuse();

	for (int i = 0; i < DATA_SIZE; i++)
		data[i] = 'a' + i % 26;
}
END_SETUP()

FN_TEST(create)
{
	struct stat stat_buf;
	int fd;

	fd = TEST_SUCC(open(FILE_PATH, O_CREAT | O_EXCL | O_WRONLY, 0644));
	TEST_RES(fstat(fd, &stat_buf),
		 stat_buf.st_mode == (S_IFREG | 0644) && stat_buf.st_size == 0);
	TEST_SUCC(close(fd));

	TEST_ERRNO(open(FILE_PATH, O_CREAT | O_EXCL | O_WRONLY, 0644), EEXIST);
}
END_TEST()

FN_TEST(cached_io)
{
	struct stat stat_buf;
	int fd;

	fd = TEST_SUCC(open(FILE_PATH, O_RDWR));
	TEST_RES(write(fd, data, DATA_SIZE), _ret == DATA_SIZE);
	TEST_RES(pread(fd, buf, sizeof(buf), 0),
		 _ret == DATA_SIZE && memcmp(buf, data, DATA_SIZE) == 0);
	TEST_SUCC(fsync(fd));
	TEST_RES(fstat(fd, &stat_buf), stat_buf.st_size == DATA_SIZE);
	TEST_RES(lseek(fd, 0, SEEK_END), _ret == DATA_SIZE);
	TEST_SUCC(close(fd));

	fd = TEST_SUCC(open(FILE_PATH, O_RDONLY | O_DIRECT));
	TEST_RES(read(fd, buf, sizeof(buf)),
		 _ret == DATA_SIZE && memcmp(buf, data, DATA_SIZE) == 0);
	TEST_SUCC(close(fd));

	fd = TEST_SUCC(open(FILE_PATH, O_RDONLY));
	TEST_RES(pread(fd, buf, 26, 4096 + 26),
		 _ret == 26 && memcmp(buf, data + 4096 + 26, 26) == 0);
	TEST_RES(pread(fd, buf, sizeof(buf), DATA_SIZE), _ret == 0);
	TEST_SUCC(close(fd));
}
END_TEST()

FN_TEST(direct_io)
{
	int fd;

	fd = TEST_SUCC(open(DIRECT_PATH, O_CREAT | O_RDWR, 0644));
	TEST_RES(pwrite(fd, data, DATA_SIZE, 0), _ret == DATA_SIZE);
	TEST_RES(pwrite(fd, "HELLO", 5, 4096), _ret == 5);
	TEST_RES(pread(fd, buf, sizeof(buf), 0),
		 _ret == DATA_SIZE && memcmp(buf, data, 4096) == 0 &&
			 memcmp(buf + 4096, "HELLO", 5) == 0 &&
			 memcmp(buf + 4101, data + 4101, DATA_SIZE - 4101) ==
				 0);
	TEST_ERRNO(pwrite(fd, data, 1, MAX_FILE_SIZE), EFBIG);
	TEST_SUCC(close(fd));
}
END_TEST()

FN_TEST(truncate)
{
	struct stat stat_buf;
	int fd;

	TEST_SUCC(truncate(FILE_PATH, 2));
	TEST_RES(stat(FILE_PATH, &stat_buf), stat_buf.st_size == 2);

	fd = TEST_SUCC(open(FILE_PATH, O_RDWR));
	TEST_SUCC(ftruncate(fd, 4));
	TEST_RES(read(fd, buf, sizeof(buf)),
		 _ret == 4 && memcmp(buf, "ab\0\0", 4) == 0);
	TEST_SUCC(close(fd));

	fd = TEST_SUCC(open(FILE_PATH, O_WRONLY | O_TRUNC));
	TEST_RES(fstat(fd, &stat_buf), stat_buf.st_size == 0);
	TEST_SUCC(close(fd));
}
END_TEST()

FN_TEST(chmod)
{
	struct stat stat_buf;

	TEST_SUCC(chmod(FILE_PATH, 0600));
	TEST_RES(stat(FILE_PATH, &stat_buf),
		 stat_buf.st_mode == (S_IFREG | 0600));
}
END_TEST()

FN_TEST(stop_fuse)
{
	TEST_SUCC(unlink(FILE_PATH));
	TEST_SUCC(unlink(DIRECT_PATH));
	TEST_SUCC(stop_fuse());
}
END_TEST()
